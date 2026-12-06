// Library navigation is independent from EmulatorJS controls.
function visibleControls() {
  const dialog = document.querySelector('dialog[open]');
  return [...(dialog || document).querySelectorAll(dialog ? 'a[href], button' : '.card, .chip, .library-tabs button, #show-more')]
    .filter(el => !el.disabled && el.getClientRects().length && !el.closest('[hidden]'));
}
function move(dx, dy) {
  const items = visibleControls(), active = document.activeElement;
  if (!items.includes(active)) { items[0]?.focus(); return; }
  const r = active.getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2;
  let best, distance = Infinity;
  for (const el of items) {
    if (el === active) continue;
    const q = el.getBoundingClientRect(), vx = q.x + q.width / 2 - x, vy = q.y + q.height / 2 - y;
    const forward = dx ? vx * dx : vy * dy;
    if (forward < 8) continue;
    const score = forward + Math.abs(dx ? vy : vx) * 3;
    if (score < distance) { best = el; distance = score; }
  }
  best?.focus({ preventScroll: true }); best?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}
document.addEventListener('keydown', e => {
  if (e.target.matches('input, select, textarea') || e.altKey || e.ctrlKey || e.metaKey) return;
  const directions = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
  if (directions[e.key]) { e.preventDefault(); move(...directions[e.key]); }
});
let frame = 0, last = 0, held = false;
function poll(now) {
  frame = 0;
  if (document.hidden) return;
  const pads = [...(navigator.getGamepads?.() || [])].filter(Boolean);
  for (const pad of pads.slice(0, 1)) {
    const b = n => pad.buttons[n]?.pressed;
    const dx = b(14) ? -1 : b(15) ? 1 : Math.abs(pad.axes[0] || 0) > .65 ? Math.sign(pad.axes[0]) : 0;
    const dy = b(12) ? -1 : b(13) ? 1 : Math.abs(pad.axes[1] || 0) > .65 ? Math.sign(pad.axes[1]) : 0;
    if ((dx || dy) && now - last > 220) { move(dx, dy); last = now; }
    if (!held && b(0)) { const items = visibleControls(); (items.includes(document.activeElement) ? document.activeElement : items[0])?.click(); }
    if (!held && b(1)) document.querySelector('dialog[open]')?.close();
    held = b(0) || b(1);
  }
  if (pads.length) frame = requestAnimationFrame(poll);
}
function start() { if (!frame) frame = requestAnimationFrame(poll); }
window.addEventListener('gamepadconnected', start);
document.addEventListener('visibilitychange', () => { if (document.hidden) { cancelAnimationFrame(frame); frame = 0; } else start(); });
start();
