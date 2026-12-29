function chatTime(seconds, now = new Date()) {
  const d = new Date(seconds * 1000);
  const p = n => String(n).padStart(2, '0');
  const day = x => Date.UTC(x.getFullYear(), x.getMonth(), x.getDate());
  const days = (day(now) - day(d)) / 864e5;
  if (days === 0) return `${p(d.getHours())}:${p(d.getMinutes())}`;
  if (days === 1) return 'Вчора';
  const yy = d.getFullYear() === now.getFullYear() ? '' : `.${String(d.getFullYear()).slice(-2)}`;
  return `${p(d.getDate())}.${p(d.getMonth() + 1)}${yy}`;
}
if (typeof module !== 'undefined') module.exports = Object.assign(chatTime, { chatTime });
