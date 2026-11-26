// build-worker.js: a game built from the person's ROM, all in this page:
// the recompiler (3dsrecomp.wasm) unpacks it and writes its C, workers of
// LLVM compile and link that, the recompiler puts Pocket Native together
// around it, and the folder comes back as a zip. The ROM is read a piece at
// a time and never leaves the machine.

import { Wasi, Dir, File, Outside, lookup, put } from './wasi.js';

const FONT_URL = 'https://raw.githubusercontent.com/azahar-emu/azahar/c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/shared_font.app.romfs.h';
const MII_URL = 'https://raw.githubusercontent.com/azahar-emu/azahar/c9e1e946a0b5d30a58ae14dee83c1f203a49622d/externals/open_source_archives/include/mii.app.romfs.h';

const say = (text) => postMessage({ say: text });

// the person's file, read through a window of 4 MiB
function reader(blob) {
  const sync = new FileReaderSync();
  let start = -1, window = null;
  return {
    size: blob.size,
    read(at, length) {
      if (length > 4 << 20) return new Uint8Array(sync.readAsArrayBuffer(blob.slice(at, at + length)));
      if (start < 0 || at < start || at + length > start + window.length) {
        start = at;
        window = new Uint8Array(sync.readAsArrayBuffer(blob.slice(at, at + (4 << 20))));
      }
      return window.subarray(at - start, at - start + length);
    },
  };
}

// the kit's files from kit.pack: u32 name length, name, u32 mode, u64 size, bytes
function unpack(buffer) {
  const dir = new Dir();
  const view = new DataView(buffer);
  for (let at = 0; at < buffer.byteLength; ) {
    const length = view.getUint32(at, true);
    const name = new TextDecoder().decode(new Uint8Array(buffer, at + 4, length));
    const size = Number(view.getBigUint64(at + 8 + length, true));
    const start = at + 16 + length;
    put(dir, name, new File(new Uint8Array(buffer, start, size)));
    at = start + size;
  }
  return dir;
}

const fetched = async (url, as = 'arrayBuffer') => {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`could not download ${url}, ${response.status}`);
  return response[as]();
};

onmessage = async ({ data: { rom, keys, precache, jobs } }) => {
  try {
    postMessage({ done: await build(rom, keys, precache, jobs) });
  } catch (error) {
    postMessage({ failed: String(error.message || error) });
  }
};

async function build(rom, keys, precache, jobs) {
  say('== getting the recompiler, the compiler and the kit');
  const [recomp, llvm, kitPack, includePack, font, mii] = await Promise.all([
    WebAssembly.compileStreaming(fetch('3dsrecomp.wasm')),
    WebAssembly.compileStreaming(fetch('llvm.wasm')),
    fetched('kit.pack'),
    fetched('include.pack'),
    fetched(FONT_URL),
    fetched(MII_URL),
  ]);
  const kit = unpack(kitPack);
  const work = new Dir();
  put(work, 'shared_font.app.romfs.h', new File(new Uint8Array(font)));
  put(work, 'mii.app.romfs.h', new File(new Uint8Array(mii)));
  const kind = (rom.name.match(/\.[^.]+$/) || ['.3ds'])[0].toLowerCase();
  const roms = new Dir();
  roms.entries.set('game' + kind, new Outside(reader(rom)));
  const preopens = { '/rom': roms, '/work': work, '/out': new Dir(), '/kit': kit };
  const args = ['3dsrecomp', 'kit', '/rom/game' + kind, '/out', '--kit', '/kit', '--work', '/work'];
  if (keys) {
    preopens['/keys'] = new Dir();
    put(preopens['/keys'], 'aes_keys.txt', new File(new Uint8Array(await keys.arrayBuffer())));
    args.push('--keys', '/keys/aes_keys.txt');
  }
  if (precache) args.push('--precache');
  const env = {
    RECOMP_TARGET: 'aarch64-linux-gnu',
    RECOMP_A64: '1',
    CC: 'clang',
    RECOMP_LD: 'ld.lld',
    RECOMP_CFLAGS: '-DRECOMP_FASTMEM -ffreestanding -nostdlibinc -isystem /include',
  };
  const run = (step) => {
    const wasi = new Wasi({ args: [...args, step], env, preopens, say });
    const code = wasi.start(new WebAssembly.Instance(recomp, wasi.imports()));
    if (code !== 0) throw new Error(`the recompiler stopped (${code}), the lines above say why`);
  };

  run('--prepare');
  const plan = JSON.parse(new TextDecoder().decode(lookup(work, 'plan.json').bytes()));
  const output = (command) => command[command.indexOf('-o') + 1];
  const take = (path) => lookup(work, path.replace(/^\/work\//, ''));

  // each file compiled with the headers beside it, by as many workers as
  // the machine has room for
  const dir = plan.compile[0][0][plan.compile[0][0].indexOf('-I') + 1];
  const headers = {};
  for (const [name, node] of take(dir).entries) {
    if (node instanceof File && /\.(h|inc)$/.test(name)) headers[`${dir}/${name}`] = node.bytes();
  }
  const include = Object.fromEntries([...unpack(includePack).entries].map(([name, node]) => [name, node.bytes()]));
  const workers = Array.from({ length: Math.max(1, Math.min(jobs, plan.compile.length)) }, () => {
    const worker = new Worker(new URL('./cc-worker.js', import.meta.url), { type: 'module' });
    worker.postMessage({ module: llvm, include });
    return worker;
  });
  const started = Date.now();
  say(`== compiling ${plan.compile.length} files, ${workers.length} at a time, the longest part`);
  const queue = plan.compile.map((steps, id) => ({ id, steps }));
  let done = 0;
  const failures = [];
  await Promise.all(
    workers.map(async (worker) => {
      for (let job; (job = queue.shift()); ) {
        const first = job.steps[0], last = job.steps[job.steps.length - 1];
        const source = first[Math.max(first.indexOf('-c'), first.indexOf('-E')) + 1];
        const files = { ...headers, [source]: take(source).bytes().slice() };
        const result = await new Promise((resolve) => {
          worker.onmessage = ({ data }) => resolve(data);
          worker.postMessage({ id: job.id, steps: job.steps, files, output: output(last) });
        });
        if (result.code !== 0) {
          failures.push(`${source}: ${result.said}`);
          continue;
        }
        put(work, output(last).replace(/^\/work\//, ''), new File(result.bytes));
        // the C is done with, and its memory with it
        take(source.slice(0, source.lastIndexOf('/'))).entries.delete(source.slice(source.lastIndexOf('/') + 1));
        postMessage({ progress: ++done, of: plan.compile.length });
      }
    }),
  );
  if (failures.length) throw new Error(`${failures.length} files did not compile:\n${failures.slice(0, 3).join('\n')}`);
  say(`compiled in ${Math.round((Date.now() - started) / 1000)} s, linking`);
  const objects = {};
  for (const path of plan.link.filter((arg) => arg.endsWith('.o'))) objects[path] = take(path).bytes();
  const linked = await new Promise((resolve) => {
    workers[0].onmessage = ({ data }) => resolve(data);
    workers[0].postMessage({ id: 'link', steps: [plan.link], files: objects, output: output(plan.link) });
  });
  workers.forEach((worker) => worker.terminate());
  if (linked.code !== 0) throw new Error(`linking failed:\n${linked.said}`);
  put(work, output(plan.link).replace(/^\/work\//, ''), new File(linked.bytes));

  run('--finish');
  say('== packing the folder');
  return zip(preopens['/out']);
}

// a store-only zip of a folder, ZIP64 where a file or its place passes 4 GiB
const CRC = new Uint32Array(256).map((_, n) => {
  for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
  return n >>> 0;
});
function crc32(bytes) {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) crc = CRC[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}
function zip(root) {
  const parts = [], central = [];
  let at = 0;
  const walk = (dir, prefix) => {
    for (const [name, node] of dir.entries) {
      if (node instanceof Dir) {
        walk(node, `${prefix}${name}/`);
        continue;
      }
      const bytes = node.bytes ? node.bytes() : node.read(0, node.size);
      const path = new TextEncoder().encode(prefix + name);
      const big = bytes.length >= 0xffffffff || at >= 0xffffffff;
      const crc = crc32(bytes);
      const extra = big ? 20 : 0;
      const local = new DataView(new ArrayBuffer(30 + path.length + extra));
      local.setUint32(0, 0x04034b50, true);
      local.setUint16(4, big ? 45 : 20, true);
      local.setUint16(6, 0x0800, true);
      local.setUint32(14, crc, true);
      local.setUint32(18, big ? 0xffffffff : bytes.length, true);
      local.setUint32(22, big ? 0xffffffff : bytes.length, true);
      local.setUint16(26, path.length, true);
      local.setUint16(28, extra, true);
      new Uint8Array(local.buffer).set(path, 30);
      if (big) {
        local.setUint16(30 + path.length, 1, true);
        local.setUint16(32 + path.length, 16, true);
        local.setBigUint64(34 + path.length, BigInt(bytes.length), true);
        local.setBigUint64(42 + path.length, BigInt(bytes.length), true);
      }
      central.push({ path, crc, size: bytes.length, offset: at, run: /(\.sh|\/pocket-native)$/.test(prefix + name) });
      parts.push(local.buffer, bytes);
      at += local.byteLength + bytes.length;
    }
  };
  walk(root, '');
  const start = at;
  for (const { path, crc, size, offset, run } of central) {
    const big = size >= 0xffffffff || offset >= 0xffffffff;
    const extra = big ? 28 : 0;
    const entry = new DataView(new ArrayBuffer(46 + path.length + extra));
    entry.setUint32(0, 0x02014b50, true);
    entry.setUint16(4, 0x031e, true);
    entry.setUint16(6, big ? 45 : 20, true);
    entry.setUint16(8, 0x0800, true);
    entry.setUint32(16, crc, true);
    entry.setUint32(20, big ? 0xffffffff : size, true);
    entry.setUint32(24, big ? 0xffffffff : size, true);
    entry.setUint16(28, path.length, true);
    entry.setUint16(30, extra, true);
    entry.setUint32(38, ((run ? 0o100755 : 0o100644) << 16) >>> 0, true);
    entry.setUint32(42, big ? 0xffffffff : offset, true);
    new Uint8Array(entry.buffer).set(path, 46);
    if (big) {
      entry.setUint16(46 + path.length, 1, true);
      entry.setUint16(48 + path.length, 24, true);
      entry.setBigUint64(50 + path.length, BigInt(size), true);
      entry.setBigUint64(58 + path.length, BigInt(size), true);
      entry.setBigUint64(66 + path.length, BigInt(offset), true);
    }
    parts.push(entry.buffer);
    at += entry.byteLength;
  }
  const size = at - start;
  // the ZIP64 end records, then the plain one pointing past 4 GiB with all ones
  const end64 = new DataView(new ArrayBuffer(56 + 20));
  end64.setUint32(0, 0x06064b50, true);
  end64.setBigUint64(4, 44n, true);
  end64.setUint16(12, 45, true);
  end64.setUint16(14, 45, true);
  end64.setBigUint64(24, BigInt(central.length), true);
  end64.setBigUint64(32, BigInt(central.length), true);
  end64.setBigUint64(40, BigInt(size), true);
  end64.setBigUint64(48, BigInt(start), true);
  end64.setUint32(56, 0x07064b50, true);
  end64.setBigUint64(64, BigInt(at), true);
  end64.setUint32(72, 1, true);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, Math.min(central.length, 0xffff), true);
  end.setUint16(10, Math.min(central.length, 0xffff), true);
  end.setUint32(12, Math.min(size, 0xffffffff), true);
  end.setUint32(16, Math.min(start, 0xffffffff), true);
  parts.push(end64.buffer, end.buffer);
  return new Blob(parts, { type: 'application/zip' });
}
