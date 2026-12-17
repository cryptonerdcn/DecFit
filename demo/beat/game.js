'use strict';

// All times are milliseconds on the backing track. Only the player and recorded
// actions can hit a drum. A note passing its deadline is a miss or a dodge.
const $ = id => document.getElementById(id);
const track = $('track');
const tick = 60000 / chart.bpm / 4;
const windowMs = 73;
const grid = chart.steps.join('');
const notes = Array.from(grid, (symbol, i) => ({
  at: i * tick, lane: 'RX'.includes(symbol) ? 1 : 0, bomb: 'xX'.includes(symbol)
})).filter((_, i) => grid[i] !== '.');
const total = notes.filter(n => !n.bomb).length;
const lastBeat = notes[notes.length - 1].at + windowMs;
const game = {mode: 'player', phase: 'idle', muted: false};
let chinese = location.hash === '#zh' || (!location.hash && navigator.language.startsWith('zh'));
let sound;
const tr = (en, zh) => chinese ? zh : en;

function reset() {
  Object.assign(game, {
    combo: 0, best: 0, hits: 0, errors: 0, dodges: 0, next: 0,
    sticks: [-Infinity, -Infinity], feedback: [null, null], action: null,
    objects: notes.map(n => ({...n, done: false}))
  });
}
reset();

function feedback(lane, type, time) {
  game.feedback[lane] = {type, time};
  if (type === 'miss' || type === 'boom' || type === 'stray') {
    game.errors++;
    game.combo = 0;
  }
}

function expire(time) {
  for (const n of game.objects) {
    if (n.done || time <= n.at + windowMs) continue;
    n.done = true;
    if (n.bomb) game.dodges++;
    feedback(n.lane, n.bomb ? 'dodge' : 'miss', n.at + windowMs);
  }
}

function drumSound(lane, error) {
  if (!sound || game.muted) return;
  const at = sound.currentTime;
  const voice = sound.createOscillator();
  const gain = sound.createGain();
  const pitch = error ? 80 : [207, 316][lane];
  voice.type = error ? 'triangle' : 'sine';
  voice.frequency.setValueAtTime(pitch * 1.72, at);
  voice.frequency.exponentialRampToValueAtTime(pitch, at + 0.03);
  gain.gain.setValueAtTime(0.001, at);
  gain.gain.exponentialRampToValueAtTime(0.55, at + 0.002);
  gain.gain.exponentialRampToValueAtTime(0.001, at + 0.16);
  voice.connect(gain).connect(sound.destination);
  voice.start(at);
  voice.stop(at + 0.17);
}

function strike(lane, time) {
  expire(time);
  game.sticks[lane] = time;
  const candidates = game.objects.filter(n =>
    !n.done && n.lane === lane && Math.abs(time - n.at) <= windowMs);
  candidates.sort((a, b) => Math.abs(time - a.at) - Math.abs(time - b.at));
  const n = candidates[0];
  drumSound(lane, !n || n.bomb);
  if (!n) return feedback(lane, 'stray', time);
  n.done = true;
  if (n.bomb) return feedback(lane, 'boom', time);
  game.hits++;
  game.best = Math.max(game.best, ++game.combo);
  feedback(lane, Math.abs(time - n.at) <= 35 ? 'perfect' : 'great', time);
}

function advance(time) {
  // Apply all replies at their recorded times, even after a delayed display frame.
  while (game.next < game.moves.length && game.moves[game.next][0] <= time) {
    const move = game.moves[game.next++];
    game.action = move;
    if (move[1] !== 'wait') strike(move[1] === 'left' ? 0 : 1, move[0]);
  }
  expire(time);
}

function modeName() {
  if (game.mode === 'player') return tr('Your turn', '自己打');
  if (game.mode === 'sample') return tr('M4 Pro replay', 'M4 Pro 回放');
  return tr('Local run replay', '本机记录回放');
}

function labels() {
  const active = game.phase === 'running' || game.phase === 'starting';
  document.documentElement.lang = chinese ? 'zh-Hans' : 'en';
  $('language').textContent = tr('中文', 'English');
  $('mute').textContent = game.muted ? tr('Muted', '已静音') : tr('Sound on', '声音开');
  $('mute').setAttribute('aria-pressed', String(game.muted));
  $('heading').textContent = active ? modeName() : game.phase === 'done'
    ? game.hits + ' / ' + total + tr(' hits', ' 命中') : tr('Hit all 65 notes', '挑战 65 连击');
  $('hint').textContent = active && game.mode !== 'player' ? tr(
    'Coba chose left, right or wait. Each hit counts when the answer arrived.',
    'Coba 每次选左、右或等待。按回答到达的时间判定是否命中。') : tr(
    'Press D or F as a note lands. You can also tap the left or right drum. Skip the bombs.',
    '音符落到鼓面时，按 D 敲左鼓、F 敲右鼓，也可以直接点鼓面。遇到炸弹别敲。');
  $('start').textContent = active ? tr('Stop', '停止') : tr('Play', '自己打');
  $('replay').textContent = tr('Coba replay', '看 Coba 回放');
  $('load').textContent = tr('Load run', '载入战绩');
  $('about').textContent = tr('Test your CPU with DecFit', '让本机的 DecFit 打一局');
  $('details').textContent = tr(
    'Start Coba in DecFit. Run play.pl or play.ps1 in this folder. Select Load run and open the new JSON file. See README.md in the ZIP or docs/guides/beat.md in the repository.',
    '用 DecFit 启动 Coba，再运行本目录的 play.pl 或 play.ps1。点「载入战绩」，打开生成的 JSON 文件。命令见压缩包里的 README_cn.md 或仓库里的 docs/guides/beat_cn.md。');
  $('stage').setAttribute('aria-label', tr('Red left, blue right. Skip bombs.', '红色左鼓，蓝色右鼓，躲开炸弹。'));
  $('left').setAttribute('aria-label', tr('Left drum', '左鼓'));
  $('right').setAttribute('aria-label', tr('Right drum', '右鼓'));
  $('status').textContent = game.phase === 'done'
    ? modeName() + ' · ' + game.best + tr(' best combo · ', ' 最高连击 · ') + game.errors + tr(' errors', ' 次失误')
    : game.phase === 'running' && game.mode !== 'player'
      ? tr('Recorded actions. No live requests.', '当前为回放，不发送请求。') : '';
  $('replay').disabled = $('load').disabled = !game.ready || active;
  $('start').disabled = !game.ready;
  if (game.ready) scheduleDraw();
}

function stop(phase = 'idle') {
  game.phase = phase;
  track.pause();
  if (phase === 'idle') {
    game.mode = 'player';
    reset();
  }
  labels();
}

async function start(mode, moves = []) {
  if (!game.ready || ['running','starting'].includes(game.phase)) return;
  reset();
  Object.assign(game, {phase: 'starting', mode, moves});
  labels();
  try {
    if (window.AudioContext) {
      sound ??= new AudioContext();
      sound.resume().catch(() => {});
    }
    track.currentTime = 0;
    await track.play();
    if (game.phase === 'starting') game.phase = 'running';
    labels();
  } catch {
    if (game.phase !== 'starting') return;
    stop();
    $('status').textContent = tr('Cannot play beat.mp3. Extract the entire ZIP.', '无法播放 beat.mp3，请完整解压。');
  }
}

track.onended = () => {
  if (game.phase !== 'running') return;
  advance(15000);
  stop('done');
};
document.addEventListener('visibilitychange', () => {
  if (document.hidden && ['running','starting'].includes(game.phase)) stop();
});
$('start').onclick = () => ['running','starting'].includes(game.phase) ? stop() : start('player');
$('replay').onclick = () => start('sample', recording);
$('load').onclick = () => $('file').click();
$('file').onchange = async () => {
  const file = $('file').files[0];
  if (!file) return;
  $('file').value = '';
  try {
    if (file.size > 1024 * 1024) throw Error();
    const data = JSON.parse((await file.text()).replace(/^\uFEFF/, ''));
    let last = 0;
    if (data.format !== 'decfit-beat/1' || data.model !== chart.model ||
        !Number.isInteger(data.calls) || data.calls < 1 || !Array.isArray(data.moves) ||
        data.moves.length > data.calls) throw Error();
    for (const move of data.moves) {
      if (!Array.isArray(move) || move.length !== 3) throw Error();
      const [t, choice, ms] = move;
      if (!Number.isFinite(t) || t < last || t > 15000 || !['left','right','wait'].includes(choice) ||
          !Number.isFinite(ms) || ms < 0 || ms > t + 1) throw Error();
      last = t;
    }
    start('local', data.moves);
  } catch {
    $('status').textContent = tr('Select the JSON file from the Beat runner.', '请选择音游脚本生成的 JSON 文件。');
  }
};
$('language').onclick = () => { chinese = !chinese; labels(); };
$('mute').onclick = () => { track.muted = game.muted = !game.muted; labels(); };
function tap(lane) {
  const time = track.currentTime * 1000;
  if (game.mode === 'player' && game.phase === 'running' && time <= lastBeat) strike(lane, time);
}
for (const [i, id] of ['left', 'right'].entries()) {
  $(id).onpointerdown = e => { if (e.button === 0) { e.preventDefault(); tap(i); } };
  $(id).onclick = e => { if (e.detail === 0) tap(i); };
}
document.addEventListener('keydown', e => {
  if (e.repeat || e.altKey || e.ctrlKey || e.metaKey) return;
  if (e.code === 'Escape') stop();
  if (game.phase !== 'running') return;
  const lane = {KeyD:0, ArrowLeft:0, KeyF:1, ArrowRight:1}[e.code];
  if (lane !== undefined) { e.preventDefault(); tap(lane); }
});
labels();
