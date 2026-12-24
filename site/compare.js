// Keep the top-ten results readable before scripts load and without JavaScript.
(() => {
  const section = document.getElementById('compare');
  const group = section.querySelector('.cutoffs');
  const buttons = group.querySelectorAll('button');
  const cells = section.querySelectorAll('td[data-hits]');
  const columns = section.querySelectorAll('.scores thead th');
  const fmt = new Intl.NumberFormat('en-US');
  function show(cutoff) {
    for (const button of buttons) {
      button.setAttribute('aria-pressed', String(button.dataset.cutoff === cutoff));
    }
    const position = ['1', '5', '10'].indexOf(cutoff);
    for (const cell of cells) {
      const total = Number(columns[cell.cellIndex].dataset.total);
      const count = Number(cell.dataset.hits.split(' ')[position]);
      const rate = (100 * count / total).toFixed(1) + '%';
      cell.style.setProperty('--rate', rate);
      cell.querySelector('span').textContent = rate;
      cell.querySelector('small').textContent = fmt.format(count) + ' / ' + fmt.format(total);
    }
    section.querySelector('#hit-label').textContent = cutoff === '1'
      ? 'Found a match in the first result'
      : 'Found a match in the top ' + cutoff + ' results';
  }
  for (const button of buttons) {
    button.addEventListener('click', () => show(button.dataset.cutoff));
  }
  group.hidden = false;
})();
