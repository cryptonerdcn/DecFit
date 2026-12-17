'use strict';

const ctx = $('stage').getContext('2d');
const ink = '#100c27', white = '#fffaf2', gold = '#ffdf55';
const colors = ['#ff6578', '#3edcff'];
const center = lane => lane === 0 ? 204 : 876;
const clamp = x => Math.max(0, Math.min(1, x));
const decay = (age, width) => Math.exp(-Math.max(0, age) / width);
const pictures = {};

function box(x, y, w, h, r, color) {
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.roundRect(x, y, w, h, r);
  ctx.fill();
}
function circle(x, y, r, color) {
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.arc(x,y,r,0,Math.PI * 2);
  ctx.fill();
}
function line(x, y, endX, endY, width, color) {
  ctx.beginPath();
  ctx.moveTo(x, y);
  ctx.lineTo(endX, endY);
  ctx.lineCap = 'round';
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.stroke();
}
function text(value, x, y, size, color = white, width = 980) {
  ctx.font = '900 ' + size + 'px system-ui, sans-serif';
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  ctx.fillStyle = color;
  ctx.fillText(value, x, y, width);
}

function sprite(n, x, y, scale) {
  ctx.save();
  ctx.translate(x, y);
  ctx.scale(scale, scale);
  if (n.bomb) {
    line(15,-33,44,-67,8,gold);
    circle(45,-65,10,gold);
    circle(0,0,55,gold);
    circle(0,0,47,ink);
    line(-17,-17,17,17,11,gold);
    line(-17,17,17,-17,11,gold);
  } else {
    const dir = n.lane ? 1 : -1;
    box(-83,-37,166,74,37,white);
    box(-78,-32,156,64,32,colors[n.lane]);
    box(-53,-26,106,7,4,'#ffffff62');
    line(-28,1,28,1,10,white);
    for (const s of [-1,1]) line(dir*12,s*14,dir*29,1,9,white);
  }
  ctx.restore();
}

function falling(time) {
  for (const n of game.objects) {
    if (n.done || n.at - time > 900) continue;
    const progress = 1 - (n.at - time) / 900;
    const x = center(n.lane) + (n.lane ? 45 : -45) * (1 - progress);
    sprite(n,x,137 + 625 * progress,0.73 + 0.27 * progress);
  }
}

function cat(time, win) {
  const beatAngle = time / (tick * 4) * 2 * Math.PI;
  const recent = Math.max(...game.sticks);
  const tilt = Math.sin(beatAngle / 2)*0.048 + (game.sticks[0] > game.sticks[1] ? -1 : 1)*0.04*decay(time-recent,170);
  const face = win ? 3 : time % 3180 < 82 && time > 0 ? 1 : time > 11100 ? 2 : 0;
  ctx.save();
  ctx.translate(540,450 + 10*Math.sin(beatAngle) - (win ? 15 : 0));
  ctx.rotate(tilt);
  ctx.drawImage(pictures.band, (face%2)*540, Math.floor(face/2)*428, 540,428, -270,-276,540,428);
  ctx.restore();
}

function arm(time, lane, win) {
  const side = lane ? 1 : -1;
  const age = time - game.sticks[lane];
  const force = clamp(1-(age-22)/95);
  const x = 540+side*(139+19*force+(win ? 32:0));
  const y = 643+54*force+7*Math.cos(time/75)-(win ? 108:0);
  const tipX = 540+side*(254+78*force+(win ? 35:0));
  const tipY = 475+283*force+11*Math.cos(time/75+side)-(win ? 141:0);
  line(x-side*32,y+67,x,y,87,ink);
  line(x-side*32,y+67,x,y,69,'#363256');
  for (const [width,c] of [[30,ink],[19,'#ffa352'],[9,'#ffdf91']]) {
    line(x-(tipX-x)*0.32,y-(tipY-y)*0.32,tipX,tipY,width,c);
  }
  circle(tipX,tipY,20,ink);
  circle(tipX,tipY,15,'#ffdf9a');
  circle(x,y,51,ink);
  const glove = ctx.createLinearGradient(x,y-45,x,y+45);
  glove.addColorStop(0,white);
  glove.addColorStop(1,'#ffbcbe');
  circle(x,y,44,glove);
  for (const side of [-1,1]) line(x+11*side,y+17,x+10*side,y+35,4,'#b57c8d');
}

function drums(time) {
  for (const lane of [0,1]) {
    const age = time-game.sticks[lane];
    const x = center(lane);
    const down = 13*decay(age,67);
    ctx.drawImage(pictures.drums,540*lane,0,540,380,540*lane,650+down,540,380);
    const effect = game.feedback[lane];
    if (!effect || time - effect.time > 345) {
      text(lane ? 'F':'D', x,858+down,38);
      continue;
    }
    const good = ['great','perfect','dodge'].includes(effect.type);
    const msg = {perfect:'PERFECT',great:'GREAT',miss:'MISS',boom:'BOOM',dodge:tr('DODGED','躲开'),stray:tr('EXTRA','多敲')}[effect.type];
    text(msg,x,858+down,38,good ? gold : '#ff8090',222);
    const k = clamp((time-effect.time)/330);
    ctx.save();
    ctx.globalAlpha = 1-k;
    for (let j=0; j<11; j++) {
      const angle = (j+1)*Math.PI/12;
      const dist = k*(168+53*Math.cos(j*7));
      const px = x+Math.cos(angle)*dist, py = 757-Math.sin(angle)*dist+40*k*k;
      line(px,py,px+20*Math.cos(angle),py-20*Math.sin(angle),7,j%2===0 ? white : colors[lane]);
    }
    ctx.restore();
  }
}

function hud(time, finished) {
  const player = game.mode === 'player';
  const last = game.action;
  box(0,0,1080,168,0,'#150f32');
  box(0,167,1080*clamp(time/15000),6,0,gold);
  text(modeName().toUpperCase(),540,45,33,'#cdc2ff');
  for (let i=0;i<3;i++) {
    const x = 108+i*344;
    sprite({lane:i===2 ? 1 : 0, bomb:i===1},x,114,0.52);
    const keys = player ? ['D',tr('SKIP','别敲'),'F'] : [tr('LEFT','左'),tr('SKIP','别敲'),tr('RIGHT','右')];
    text(keys[i],x+130,117,45,[colors[0],gold,colors[1]][i],162);
  }
  const count = game.combo || (time<notes[0].at ? 'GO!' : '0');
  const size = (count==='GO!' ? 85 : 112) + 13*decay(time-Math.max(...game.sticks),55);
  text(count,540,703,size,gold,232);
  if (count !== 'GO!') text('COMBO',540,784,30);
  box(29,951,1022,97,24,'#211b40');
  text('128 BPM',168,1000,34);
  text(game.hits+' / '+total,520,1000,46,gold);
  text(player ? game.errors+tr(' errors',' 次失误') : last ? Math.round(last[2])+' ms' : '—',890,1000,36);
  if (!finished) return;
  ctx.save();
  ctx.translate(540,676);
  ctx.rotate(-0.065);
  box(-393,-86,786,172,41,ink);
  box(-384,-78,768,156,38,gold);
  text(game.errors ? tr('FINISH','完成'):'FULL COMBO',0,0,95,ink,700);
  ctx.restore();
}

let pending = false;
function scheduleDraw() {
  if (pending) return;
  pending = true;
  requestAnimationFrame(draw);
}

function draw() {
  pending = false;
  const idle = game.phase === 'idle';
  const time = track.currentTime*1000;
  if (game.phase === 'running') advance(time);
  const finished = game.phase === 'done' ||
    (game.phase === 'running' && time > lastBeat && game.next === game.moves.length);
  const now = idle ? 470 : time;
  const win = finished && !game.errors;
  ctx.drawImage(pictures.stage,0,0);
  cat(now,win);
  drums(now);
  falling(now);
  for (const i of [0,1]) arm(now,i,win);
  hud(now,finished);
  if (game.phase === 'running') scheduleDraw();
}

Promise.all(['band','drums','stage'].map(async key => {
  const image = new Image();
  image.src = key+'.webp';
  await image.decode();
  pictures[key] = image;
})).then(() => {
  game.ready = true;
  labels();
}).catch(() => {
  $('status').textContent = tr('Extract all files before opening index.html.', '请先完整解压，再打开 index.html。');
});
