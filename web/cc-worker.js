// cc-worker.js: one compile or the link at a time, LLVM's clang or ld.lld
// in llvm.wasm, over files in memory: the job's own and the compiler's
// headers, given once.

import { Wasi, Dir, File, lookup, put } from './wasi.js';

let llvm, include;

onmessage = ({ data }) => {
  if (data.module) {
    llvm = data.module;
    include = new Dir();
    for (const [name, bytes] of Object.entries(data.include)) put(include, name, new File(bytes));
    return;
  }
  // a job: its steps' arguments, run in turn, the files it reads by path
  // under /work, and the file the last one writes
  const { id, steps, files, output } = data;
  const work = new Dir();
  for (const [name, bytes] of Object.entries(files)) put(work, name.replace(/^\/work\//, ''), new File(bytes));
  const said = [];
  let code = 0;
  for (const args of steps) {
    // a /tmp for anything clang makes along the way
    const wasi = new Wasi({ args, env: { TMPDIR: '/tmp' }, preopens: { '/work': work, '/include': include, '/tmp': new Dir() }, say: (line) => said.push(line) });
    try {
      // LLVM built for threads it never starts
      const imports = { ...wasi.imports(), wasi: { 'thread-spawn': () => -1 } };
      code = wasi.start(new WebAssembly.Instance(llvm, imports));
    } catch (error) {
      code = -1;
      said.push(String(error));
    }
    if (code !== 0) break;
  }
  const made = code === 0 && lookup(work, output.replace(/^\/work\//, ''));
  const bytes = made ? made.bytes().slice() : null;
  postMessage({ id, code, said: said.slice(-40).join('\n'), bytes }, bytes ? [bytes.buffer] : []);
};
