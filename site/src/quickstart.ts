// A whole config file as a numbered code block with its Copy button (the self-host page and the docs).
const esc = (s: string) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

export function fileBlock(name: string, text: string): string {
  const lines = text.replace(/\n$/, '').split('\n').map((line) => {
    const html = /^\s*#/.test(line)
      ? `<span class="c">${esc(line)}</span>`
      : esc(line).replace(/^(\s*(?:- )?)([\w.-]+:)/, '$1<span class="k">$2</span>');
    return `<span class="l">${html}</span>`;
  });
  return `<div class="code file"><div class="code-h"><span>${name}</span><button class="copy">Copy</button></div><pre tabindex="0" aria-label="${name}">${lines.join('')}</pre></div>`;
}
