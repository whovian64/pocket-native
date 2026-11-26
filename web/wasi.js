// wasi.js: the WASI preview 1 calls the recompiler and LLVM make, over a
// file system in memory. A file can also be a reader of the person's own
// file, read a piece at a time and never held whole: { size, read(at, length) }.

const E = { SUCCESS: 0, ACCES: 2, BADF: 8, EXIST: 20, INVAL: 28, IO: 29, ISDIR: 31, NOENT: 44, NOSYS: 52, NOTDIR: 54, NOTEMPTY: 55, SPIPE: 70 };
const CHARACTER = 2, DIR = 3, REGULAR = 4;
// a number for each file and folder, as an inode: clang tells files apart by it
const inodes = new WeakMap();
let lastInode = 0;
const inode = (node) => {
  if (!inodes.has(node)) inodes.set(node, ++lastInode);
  return BigInt(inodes.get(node));
};

export class Exit extends Error {
  constructor(code) {
    super(`exit ${code}`);
    this.code = code;
  }
}

export class Dir {
  constructor() {
    this.entries = new Map();
  }
}

export class File {
  constructor(data = new Uint8Array(0)) {
    this.data = data;
    this.size = data.length;
  }
  read(at, length) {
    return this.data.subarray(at, Math.min(this.size, at + length));
  }
  write(at, bytes) {
    const end = at + bytes.length;
    if (end > this.data.length) {
      const grown = new Uint8Array(Math.max(end, this.data.length * 2, 4096));
      grown.set(this.data.subarray(0, this.size));
      this.data = grown;
    }
    this.data.set(bytes, at);
    this.size = Math.max(this.size, end);
  }
  truncate(size) {
    if (size > this.data.length) this.write(this.size, new Uint8Array(size - this.size));
    this.size = size;
  }
  bytes() {
    return this.data.subarray(0, this.size);
  }
}

// a read-only file read through its reader, as a person's ROM
export class Outside {
  constructor(reader) {
    this.reader = reader;
    this.size = reader.size;
  }
  read(at, length) {
    return this.reader.read(at, Math.max(0, Math.min(length, this.size - at)));
  }
}

// the node at path from a directory, made on the way when asked to be
export function lookup(dir, path, make = false) {
  let node = dir;
  for (const part of path.split('/').filter((part) => part && part !== '.')) {
    if (!(node instanceof Dir)) return null;
    let next = node.entries.get(part);
    if (!next && make) node.entries.set(part, (next = new Dir()));
    if (!next) return null;
    node = next;
  }
  return node;
}

// puts a file at path in a directory, making the folders on the way
export function put(dir, path, file) {
  const parts = path.split('/').filter(Boolean);
  const name = parts.pop();
  lookup(dir, parts.join('/'), true).entries.set(name, file);
  return file;
}

export class Wasi {
  // args: the program's arguments, its name first; env: { NAME: value };
  // preopens: { "/work": Dir }; say: what it prints, a line at a time
  constructor({ args, env = {}, preopens, say = () => {} }) {
    this.args = args;
    this.env = Object.entries(env).map(([key, value]) => `${key}=${value}`);
    this.fds = new Map();
    this.preopened = [];
    for (const [name, dir] of Object.entries(preopens)) {
      const fd = 3 + this.preopened.length;
      this.preopened.push(name);
      this.fds.set(fd, { node: dir, at: 0, name });
    }
    this.next = 3 + this.preopened.length;
    this.say = say;
    this.lines = ['', ''];
    this.memory = null;
  }

  // runs an instance's _start, giving its exit code
  start(instance) {
    this.memory = instance.exports.memory;
    try {
      instance.exports._start();
      return 0;
    } catch (error) {
      if (error instanceof Exit) return error.code;
      throw error;
    } finally {
      this.lines.forEach((line, i) => line && this.say(line, i));
    }
  }

  view() {
    return new DataView(this.memory.buffer);
  }
  bytes(at, length) {
    return new Uint8Array(this.memory.buffer, at, length);
  }
  text(at, length) {
    return new TextDecoder().decode(this.bytes(at, length).slice());
  }
  // the node at path under a directory's fd, and its folder and name
  resolve(fd, at, length) {
    const base = this.fds.get(fd);
    if (!base || !(base.node instanceof Dir)) return { error: E.BADF };
    const parts = this.text(at, length).split('/').filter((part) => part && part !== '.');
    const stack = [base.node];
    for (const part of parts.slice(0, -1)) {
      if (part === '..') {
        if (stack.length > 1) stack.pop();
        continue;
      }
      const next = stack[stack.length - 1].entries.get(part);
      if (!(next instanceof Dir)) return { error: next ? E.NOTDIR : E.NOENT };
      stack.push(next);
    }
    const dir = stack[stack.length - 1];
    const name = parts.length ? parts[parts.length - 1] : '.';
    if (name === '..') return { dir: stack.length > 1 ? stack[stack.length - 2] : dir, name: '.', node: stack.length > 1 ? stack[stack.length - 2] : dir };
    const node = name === '.' ? dir : dir.entries.get(name);
    return { dir, name, node };
  }
  // stdin, stdout and stderr, given no node, are character devices
  stat(node, at) {
    const view = this.view();
    for (let i = 0; i < 64; i += 8) view.setBigUint64(at + i, 0n, true);
    if (node) view.setBigUint64(at + 8, inode(node), true);
    view.setUint8(at + 16, !node ? CHARACTER : node instanceof Dir ? DIR : REGULAR);
    view.setBigUint64(at + 24, 1n, true);
    view.setBigUint64(at + 32, BigInt(!node || node instanceof Dir ? 0 : node.size), true);
  }
  strings(list, pointers, buffer) {
    const view = this.view();
    for (const item of list) {
      const encoded = new TextEncoder().encode(item + '\0');
      view.setUint32(pointers, buffer, true);
      this.bytes(buffer, encoded.length).set(encoded);
      pointers += 4;
      buffer += encoded.length;
    }
    return E.SUCCESS;
  }
  sizes(list, count, size) {
    this.view().setUint32(count, list.length, true);
    this.view().setUint32(size, list.reduce((sum, item) => sum + new TextEncoder().encode(item).length + 1, 0), true);
    return E.SUCCESS;
  }
  // each iovec of a list as a piece of memory
  pieces(iovs, count) {
    const view = this.view();
    return Array.from({ length: count }, (_, i) => this.bytes(view.getUint32(iovs + i * 8, true), view.getUint32(iovs + i * 8 + 4, true)));
  }

  imports() {
    const w = this;
    const calls = {
      args_sizes_get: (count, size) => w.sizes(w.args, count, size),
      args_get: (pointers, buffer) => w.strings(w.args, pointers, buffer),
      environ_sizes_get: (count, size) => w.sizes(w.env, count, size),
      environ_get: (pointers, buffer) => w.strings(w.env, pointers, buffer),
      clock_time_get: (id, precision, at) => {
        const ns = id === 0 ? BigInt(Date.now()) * 1000000n : BigInt(Math.round(performance.now() * 1e6));
        w.view().setBigUint64(at, ns, true);
        return E.SUCCESS;
      },
      clock_res_get: (id, at) => {
        w.view().setBigUint64(at, 1000n, true);
        return E.SUCCESS;
      },
      random_get: (at, length) => {
        for (let done = 0; done < length; done += 65536) crypto.getRandomValues(w.bytes(at + done, Math.min(65536, length - done)));
        return E.SUCCESS;
      },
      proc_exit: (code) => {
        throw new Exit(code);
      },
      sched_yield: () => E.SUCCESS,
      poll_oneoff: (_in, _out, count, events) => {
        // waits are not waited: each subscription is said to be due
        const view = w.view();
        for (let i = 0; i < count; i++) {
          const userdata = view.getBigUint64(_in + i * 48, true);
          const type = view.getUint8(_in + i * 48 + 8);
          view.setBigUint64(_out + i * 32, userdata, true);
          view.setUint16(_out + i * 32 + 8, 0, true);
          view.setUint8(_out + i * 32 + 10, type);
        }
        view.setUint32(events, count, true);
        return E.SUCCESS;
      },
      fd_write: (fd, iovs, count, written) => {
        let total = 0;
        const file = w.fds.get(fd);
        for (const piece of w.pieces(iovs, count)) {
          if (fd === 1 || fd === 2) {
            const text = w.lines[fd - 1] + new TextDecoder().decode(piece);
            const lines = text.split('\n');
            w.lines[fd - 1] = lines.pop();
            lines.forEach((line) => w.say(line, fd - 1));
          } else if (file && file.node instanceof File) {
            file.node.write(file.append ? file.node.size : file.at, piece.slice());
            file.at = (file.append ? file.node.size : file.at + piece.length);
          } else {
            return E.BADF;
          }
          total += piece.length;
        }
        w.view().setUint32(written, total, true);
        return E.SUCCESS;
      },
      fd_pwrite: (fd, iovs, count, offset, written) => {
        const file = w.fds.get(fd);
        if (!file || !(file.node instanceof File)) return E.BADF;
        let at = Number(offset), total = 0;
        for (const piece of w.pieces(iovs, count)) {
          file.node.write(at, piece.slice());
          at += piece.length;
          total += piece.length;
        }
        w.view().setUint32(written, total, true);
        return E.SUCCESS;
      },
      fd_read: (fd, iovs, count, read) => {
        const file = w.fds.get(fd);
        if (fd === 0) {
          w.view().setUint32(read, 0, true);
          return E.SUCCESS;
        }
        if (!file || file.node instanceof Dir) return E.BADF;
        let total = 0;
        for (const piece of w.pieces(iovs, count)) {
          const got = file.node.read(file.at, piece.length);
          piece.set(got);
          file.at += got.length;
          total += got.length;
          if (got.length < piece.length) break;
        }
        w.view().setUint32(read, total, true);
        return E.SUCCESS;
      },
      fd_pread: (fd, iovs, count, offset, read) => {
        const file = w.fds.get(fd);
        if (!file || file.node instanceof Dir) return E.BADF;
        let at = Number(offset), total = 0;
        for (const piece of w.pieces(iovs, count)) {
          const got = file.node.read(at, piece.length);
          piece.set(got);
          at += got.length;
          total += got.length;
          if (got.length < piece.length) break;
        }
        w.view().setUint32(read, total, true);
        return E.SUCCESS;
      },
      fd_seek: (fd, offset, whence, result) => {
        if (fd <= 2) return E.SPIPE;
        const file = w.fds.get(fd);
        if (!file || file.node instanceof Dir) return E.BADF;
        const base = [0, file.at, file.node.size][whence];
        if (base === undefined) return E.INVAL;
        const at = base + Number(offset);
        if (at < 0) return E.INVAL;
        file.at = at;
        w.view().setBigUint64(result, BigInt(at), true);
        return E.SUCCESS;
      },
      fd_tell: (fd, result) => {
        const file = w.fds.get(fd);
        if (!file) return E.BADF;
        w.view().setBigUint64(result, BigInt(file.at), true);
        return E.SUCCESS;
      },
      fd_close: (fd) => (w.fds.delete(fd) ? E.SUCCESS : E.BADF),
      fd_sync: () => E.SUCCESS,
      fd_datasync: () => E.SUCCESS,
      fd_advise: () => E.SUCCESS,
      fd_fdstat_set_flags: () => E.SUCCESS,
      fd_fdstat_get: (fd, at) => {
        const file = w.fds.get(fd);
        const view = w.view();
        const type = fd <= 2 ? CHARACTER : !file ? null : file.node instanceof Dir ? DIR : REGULAR;
        if (type === null) return E.BADF;
        view.setUint8(at, type);
        view.setUint16(at + 2, 0, true);
        view.setBigUint64(at + 8, 0xffffffffffffffffn, true);
        view.setBigUint64(at + 16, 0xffffffffffffffffn, true);
        return E.SUCCESS;
      },
      fd_filestat_get: (fd, at) => {
        const file = w.fds.get(fd);
        if (!file && fd > 2) return E.BADF;
        w.stat(file && file.node, at);
        return E.SUCCESS;
      },
      fd_filestat_set_size: (fd, size) => {
        const file = w.fds.get(fd);
        if (!file || !(file.node instanceof File)) return E.BADF;
        file.node.truncate(Number(size));
        return E.SUCCESS;
      },
      fd_filestat_set_times: () => E.SUCCESS,
      fd_prestat_get: (fd, at) => {
        const file = w.fds.get(fd);
        if (!file || !file.name) return E.BADF;
        w.view().setUint8(at, 0);
        w.view().setUint32(at + 4, new TextEncoder().encode(file.name).length, true);
        return E.SUCCESS;
      },
      fd_prestat_dir_name: (fd, at, length) => {
        const file = w.fds.get(fd);
        if (!file || !file.name) return E.BADF;
        w.bytes(at, length).set(new TextEncoder().encode(file.name).subarray(0, length));
        return E.SUCCESS;
      },
      fd_readdir: (fd, at, length, cookie, used) => {
        const file = w.fds.get(fd);
        if (!file || !(file.node instanceof Dir)) return E.BADF;
        const view = w.view();
        const names = [...file.node.entries.keys()];
        let written = 0;
        for (let i = Number(cookie); i < names.length && written < length; i++) {
          const name = new TextEncoder().encode(names[i]);
          const header = new Uint8Array(24 + name.length);
          const entry = new DataView(header.buffer);
          entry.setBigUint64(0, BigInt(i + 1), true);
          entry.setBigUint64(8, inode(file.node.entries.get(names[i])), true);
          entry.setUint32(16, name.length, true);
          entry.setUint8(20, file.node.entries.get(names[i]) instanceof Dir ? DIR : REGULAR);
          header.set(name, 24);
          const room = Math.min(header.length, length - written);
          w.bytes(at + written, room).set(header.subarray(0, room));
          written += room;
        }
        view.setUint32(used, written, true);
        return E.SUCCESS;
      },
      path_open: (fd, _flags, at, length, oflags, _rights, _inherit, fdflags, result) => {
        const found = w.resolve(fd, at, length);
        if (found.error) return found.error;
        let { node } = found;
        const create = oflags & 1, directory = oflags & 2, exclusive = oflags & 4, truncate = oflags & 8;
        if (node && create && exclusive) return E.EXIST;
        if (!node) {
          if (!create) return E.NOENT;
          node = new File();
          found.dir.entries.set(found.name, node);
        }
        if (directory && !(node instanceof Dir)) return E.NOTDIR;
        if (truncate) {
          if (!(node instanceof File)) return node instanceof Dir ? E.ISDIR : E.ACCES;
          node.truncate(0);
        }
        const opened = w.next++;
        w.fds.set(opened, { node, at: 0, append: fdflags & 1 });
        w.view().setUint32(result, opened, true);
        return E.SUCCESS;
      },
      path_filestat_get: (fd, _flags, at, length, result) => {
        const found = w.resolve(fd, at, length);
        if (found.error) return found.error;
        if (!found.node) return E.NOENT;
        w.stat(found.node, result);
        return E.SUCCESS;
      },
      path_filestat_set_times: () => E.SUCCESS,
      path_create_directory: (fd, at, length) => {
        const found = w.resolve(fd, at, length);
        if (found.error) return found.error;
        if (found.node) return E.EXIST;
        found.dir.entries.set(found.name, new Dir());
        return E.SUCCESS;
      },
      path_remove_directory: (fd, at, length) => {
        const found = w.resolve(fd, at, length);
        if (found.error) return found.error;
        if (!(found.node instanceof Dir)) return found.node ? E.NOTDIR : E.NOENT;
        if (found.node.entries.size) return E.NOTEMPTY;
        found.dir.entries.delete(found.name);
        return E.SUCCESS;
      },
      path_unlink_file: (fd, at, length) => {
        const found = w.resolve(fd, at, length);
        if (found.error) return found.error;
        if (!found.node) return E.NOENT;
        if (found.node instanceof Dir) return E.ISDIR;
        found.dir.entries.delete(found.name);
        return E.SUCCESS;
      },
      path_rename: (fd, at, length, to_fd, to_at, to_length) => {
        const from = w.resolve(fd, at, length), to = w.resolve(to_fd, to_at, to_length);
        if (from.error || to.error) return from.error || to.error;
        if (!from.node) return E.NOENT;
        from.dir.entries.delete(from.name);
        to.dir.entries.set(to.name, from.node);
        return E.SUCCESS;
      },
      path_readlink: () => E.INVAL,
      path_symlink: () => E.NOSYS,
      path_link: () => E.NOSYS,
    };
    return { wasi_snapshot_preview1: new Proxy(calls, { get: (target, name) => target[name] || (() => E.NOSYS) }) };
  }
}
