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
  // a job: arguments, the files it reads by path under /work, and the file
  // it writes
  const { id, args, files, output } = data;
  const work = new Dir();
  for (const [name, bytes] of Object.entries(files)) put(work, name.replace(/^\/work\//, ''), new File(bytes));
  const said = [];
  // a /tmp for what clang makes along the way, as the preprocessed assembly
  const wasi = new Wasi({ args, env: { TMPDIR: '/tmp' }, preopens: { '/work': work, '/include': include, '/tmp': new Dir() }, say: (line) => said.push(line) });
  let code;
  try {
    // LLVM built for threads it never starts
    const imports = { ...wasi.imports(), wasi: { 'thread-spawn': () => -1 } };
    code = wasi.start(new WebAssembly.Instance(llvm, imports));
  } catch (error) {
    code = -1;
    said.push(String(error));
  }
  const made = code === 0 && lookup(work, output.replace(/^\/work\//, ''));
  const bytes = made ? made.bytes().slice() : null;
  postMessage({ id, code, said: said.slice(-40).join('\n'), bytes }, bytes ? [bytes.buffer] : []);
};
