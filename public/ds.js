// Habillage DS/DSi : couleur de menu mémorisée (comme les réglages de la console) et horloge de la barre haute.
const KEY = "retro-accent";
const ACCENTS = ["bleu", "rouge", "orange", "vert", "sarcelle", "violet", "rose"];
const root = document.documentElement;
let current = "bleu";
try { const saved = localStorage.getItem(KEY); if (ACCENTS.includes(saved)) current = saved; } catch { /* session seulement */ }
root.dataset.accent = current;

function choose(name) {
  current = name; root.dataset.accent = name;
  try { localStorage.setItem(KEY, name); } catch { /* session seulement */ }
  for (const b of document.querySelectorAll(".swatch")) b.setAttribute("aria-pressed", String(b.dataset.accent === name));
}

addEventListener("DOMContentLoaded", () => {
  const bar = document.querySelector(".top .bar");
  if (bar) {
    const clock = document.createElement("time");
    clock.className = "clock";
    const tick = () => { const d = new Date(); clock.dateTime = d.toISOString(); clock.textContent = d.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" }); };
    tick(); setInterval(tick, 15000); bar.append(clock);
  }
  const foot = document.querySelector(".foot") || document.querySelector("footer");
  if (foot) {
    const picker = document.createElement("div");
    picker.className = "theme-picker";
    picker.append("Couleur du menu :");
    for (const name of ACCENTS) {
      const b = document.createElement("button");
      b.type = "button"; b.className = "swatch"; b.dataset.accent = name; b.title = name; b.setAttribute("aria-label", `Couleur ${name}`);
      b.setAttribute("aria-pressed", String(name === current));
      b.addEventListener("click", () => choose(name));
      picker.append(b);
    }
    foot.append(picker);
  }
});
