// app.js: the page's side of a build, the work itself in build-worker.js.

const $ = (id) => document.getElementById(id);
const log = (text, error) => {
  const line = document.createElement('div');
  line.textContent = text;
  if (error) line.className = 'error';
  $('log').append(line);
  $('log').scrollTop = $('log').scrollHeight;
};

// a compile at a time on each core there is memory for, one of the
// biggest files taking up to 1.5 GB
const cores = navigator.hardwareConcurrency || 4;
const memory = navigator.deviceMemory || 8;
const jobs = Math.max(1, Math.min(cores, Math.floor(memory / 1.5)));
$('room').textContent = `This device: ${cores} cores${navigator.deviceMemory ? `, about ${memory} GB of memory` : ''}, building ${jobs} files at a time.`;

$('rom').onchange = () => ($('build').disabled = !$('rom').files.length);
$('build').onclick = () => {
  const rom = $('rom').files[0];
  const keys = $('keys').files[0] || null;
  $('build').disabled = true;
  $('save').hidden = true;
  $('log').textContent = '';
  $('bar').hidden = false;
  $('bar').removeAttribute('value');
  const started = Date.now();
  const worker = new Worker(new URL('./build-worker.js', import.meta.url), { type: 'module' });
  worker.onmessage = ({ data }) => {
    if (data.say) log(data.say);
    if (data.progress) {
      $('bar').max = data.of;
      $('bar').value = data.progress;
    }
    if (data.failed || data.done) {
      worker.terminate();
      $('build').disabled = false;
      $('bar').hidden = true;
    }
    if (data.failed) log(data.failed, true);
    if (data.done) {
      log(`done in ${Math.round((Date.now() - started) / 1000)} s`);
      $('save').href = URL.createObjectURL(data.done);
      $('save').download = `Pocket Native - ${rom.name.replace(/\.[^.]+$/, '')}.zip`;
      $('save').hidden = false;
    }
  };
  worker.onerror = (error) => log(`the build stopped: ${error.message}`, true);
  worker.postMessage({ rom, keys, precache: $('precache').checked, jobs });
};
