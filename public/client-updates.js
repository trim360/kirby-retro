if (new URLSearchParams(location.search).get('client') === 'python') { const note = document.createElement('p'); note.className = 'notice'; note.textContent = 'Le launcher Python a été retiré. Télécharge le client C++ ci-dessous ; garde tes ROMs et tes sauvegardes.'; document.querySelector('main').prepend(note); }
const parameters = new URLSearchParams(location.search);
const client = parameters.get('client'), installed = parameters.get('version');
if (['launcher', 'cpp', 'android'].includes(client) && /^\d+(\.\d+){1,3}$/.test(installed || '')) {
  const note = document.createElement('p'); note.className = 'notice'; note.setAttribute('role', 'status');
  document.querySelector('main').prepend(note);
  note.textContent = 'Vérification de la version disponible…';
  try {
    const r = await fetch('/releases.json', { signal: AbortSignal.timeout(10000), cache: 'no-cache' });
    if (!r.ok) throw new Error('unavailable');
    const releases = await r.json(), available = releases[client]?.version;
    if (!/^\d+(\.\d+){1,3}$/.test(available || '')) throw new Error('invalid version');
    const a = available.split('.').map(Number), b = installed.split('.').map(Number);
    let comparison = 0;
    for (let i = 0; i < Math.max(a.length, b.length); i++) { if ((a[i] || 0) !== (b[i] || 0)) { comparison = (a[i] || 0) - (b[i] || 0); break; } }
    note.textContent = comparison > 0 ? `Une mise à jour est disponible : ${available} (version utilisée : ${installed}). Télécharge-la ci-dessous, ferme le client puis remplace son exécutable.` : `Ton client ${installed} est à jour. Les téléchargements restent disponibles ci-dessous.`;
  } catch { note.textContent = 'La vérification des mises à jour est indisponible. Réessaie plus tard ou utilise les téléchargements ci-dessous.'; }
}
