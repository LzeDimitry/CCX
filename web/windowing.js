function rowWindow(total, scrollTop, height, rowHeight, overscan = 5) {
  total = Number.isFinite(+total) ? Math.max(0, Math.floor(+total)) : 0;
  rowHeight = Number.isFinite(+rowHeight) && +rowHeight > 0 ? +rowHeight : 1;
  height = Number.isFinite(+height) ? Math.max(0, +height) : 0;
  overscan = Number.isFinite(+overscan) ? Math.max(0, Math.floor(+overscan)) : 0;
  const maxScroll = Math.max(0, total * rowHeight - height);
  let y = Number(scrollTop);
  y = Math.min(Math.max(Number.isNaN(y) ? 0 : y, 0), maxScroll); // Safari negative / overscroll / Infinity
  const start = Math.min(Math.max(Math.floor(y / rowHeight) - overscan, 0), total);
  const end = Math.min(Math.max(Math.ceil((y + height) / rowHeight) + overscan, start), total);
  return { start, end, top: start * rowHeight, bottom: (total - end) * rowHeight };
}
if (typeof module !== 'undefined' && module.exports) module.exports = rowWindow;
