import { cleanStyle, safeHref, sanitizePastedHtml } from './paste-sanitizer';

const PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

function clean(html: string): string {
  return sanitizePastedHtml(html).html;
}

describe('sanitizePastedHtml', () => {
  it('keeps the signature marker only for the composer’s own drafts, never for a paste', () => {
    const html =
      '<p>Hi</p><div data-signature="12" onclick="x()" class="c"><p><b>Ana</b></p></div>' +
      '<div data-signature="bad id!"><p>Fake</p></div>';
    expect(sanitizePastedHtml(html, new DOMParser(), { keepSignatureBlocks: true }).html).toBe(
      '<p>Hi</p><div data-signature="12"><p><b>Ana</b></p></div><p><p>Fake</p></p>',
    );
    expect(clean(html)).not.toContain('data-signature');
  });

  it('keeps basic formatting from Word, web pages and other mail', () => {
    const word =
      '<html xmlns:o="urn:schemas-microsoft-com:office:office"><head><style>p.MsoNormal{margin:0}</style></head><body>' +
      '<!--[if gte mso 9]><xml><o:OfficeDocumentSettings/></xml><![endif]-->' +
      '<p class="MsoNormal" style="mso-line-height-alt:12pt"><b>Bold</b> <i>italic</i> <u>under</u><o:p></o:p></p>' +
      '<ul><li>One</li><li>Two</li></ul><blockquote>Quoted</blockquote>' +
      '<p><span style="color: #c00000; font-size: 14pt; mso-bidi-font-size: 11pt">red</span></p>' +
      '<div>From a div</div><h5>Small heading</h5>' +
      '<p><a href="https://example.com/page" target="_blank" rel="opener">link</a></p></body></html>';
    expect(clean(word)).toBe(
      '<p><b>Bold</b> <i>italic</i> <u>under</u></p>' +
        '<ul><li>One</li><li>Two</li></ul><blockquote>Quoted</blockquote>' +
        '<p><span style="color: #c00000; font-size: 14pt">red</span></p>' +
        '<p>From a div</p><h3>Small heading</h3>' +
        '<p><a href="https://example.com/page">link</a></p>',
    );
  });

  describe('malicious paste corpus', () => {
    const cases: readonly [string, string][] = [
      ['script', '<p>a<script>alert(1)</script>b</p>'],
      ['onerror', '<img src="x" onerror="alert(1)"><p onclick="alert(1)" onmouseover="x()">t</p>'],
      [
        'javascript: href',
        '<a href="javascript:alert(1)">x</a><a href="JaVaScRiPt:alert(1)">y</a>',
      ],
      [
        'obfuscated scheme',
        '<a href="java&#x09;script:alert(1)">x</a><a href=" &#14; javascript:alert(1)">y</a>',
      ],
      [
        'vbscript/data/file hrefs',
        '<a href="vbscript:msgbox(1)">a</a><a href="data:text/html;base64,PHNjcmlwdD4=">b</a><a href="file:///c:/x">c</a>',
      ],
      [
        'style expression',
        '<p style="width: expression(alert(1)); color: red">x</p><p style="color: expression(alert(1))">y</p>',
      ],
      [
        'style url and import',
        '<p style="background: url(https://evil.example/t.png); color: url(x)">x</p><style>@import url(https://evil.example/s.css)</style>',
      ],
      [
        'svg payloads',
        '<svg><script>alert(1)</script><a xlink:href="javascript:alert(1)"><text>x</text></a></svg><svg onload="alert(1)"/>',
      ],
      [
        'math mutation',
        '<math><mtext><table><mglyph><style><img src=x onerror=alert(1)></style></mglyph></table></mtext></math>',
      ],
      ['meta refresh', '<meta http-equiv="refresh" content="0;url=https://evil.example/">'],
      [
        'frames and objects',
        '<iframe src="https://evil.example"></iframe><object data="x.swf"></object><embed src="x"><frameset><frame src="x"></frameset>',
      ],
      [
        'forms',
        '<form action="https://evil.example"><input name="password"><button formaction="javascript:alert(1)">go</button></form>',
      ],
      [
        'base and links',
        '<base href="https://evil.example/"><link rel="stylesheet" href="https://evil.example/s.css">',
      ],
      [
        'templates and noscript',
        '<template><img src=x onerror=alert(1)></template><noscript><img src=x onerror=alert(1)></noscript>',
      ],
      [
        'srcdoc and srcset',
        '<img srcset="https://evil.example/a.png 1x" src="' +
          PNG +
          '"><iframe srcdoc="<script>alert(1)</script>"></iframe>',
      ],
    ];
    for (const [name, html] of cases) {
      it(`neutralizes ${name}`, () => {
        const out = clean(html).toLowerCase();
        for (const bad of [
          '<script',
          'onerror',
          'onclick',
          'onload',
          'onmouseover',
          'javascript:',
          'vbscript:',
          'data:text',
          'file:',
          'expression',
          'url(',
          '<svg',
          '<math',
          '<meta',
          '<iframe',
          '<object',
          '<embed',
          '<frame',
          '<form',
          '<input',
          '<button',
          '<base',
          '<link',
          '<style',
          '<template',
          'srcset',
          'srcdoc',
          'evil.example',
        ]) {
          expect(out).not.toContain(bad);
        }
      });
    }

    it('keeps the text of disarmed links', () => {
      expect(clean('<a href="javascript:alert(1)">click</a>')).toBe('click');
    });
  });

  it('removes remote images and tracking pixels, counting them', () => {
    const result = sanitizePastedHtml(
      '<p>Hi<img src="https://tracker.example/open.gif" width="1" height="1">' +
        '<img src="https://cdn.example/logo.png" alt="Logo">' +
        '<img src="http://cdn.example/x.png" style="display:none">' +
        '<img src="cid:part1@example.com">' +
        `<img src="${PNG}" alt="pasted" onload="x()"></p>`,
    );
    expect(result.removedTrackers).toBe(2);
    expect(result.removedImages).toBe(2);
    expect(result.html).toBe(`<p>Hi<img src="${PNG}" alt="pasted"></p>`);
  });

  it('refuses embedded images of other types', () => {
    const result = sanitizePastedHtml(
      '<img src="data:image/svg+xml;base64,PHN2Zz4="><img src="data:text/html,<b>">',
    );
    expect(result.html).toBe('');
    expect(result.removedImages).toBe(2);
  });

  it('allows only checked style values', () => {
    expect(cleanStyle('color: rgb(10, 20, 30); font-weight: bold; position: fixed')).toBe(
      'color: rgb(10, 20, 30); font-weight: bold',
    );
    expect(cleanStyle('color: red !important; font-size: 1e9px')).toBe('color: red');
    expect(cleanStyle('color: \\65 xpression(1)')).toBe('');
  });

  it('accepts only http, https and mailto links', () => {
    expect(safeHref('https://example.com')).toBe('https://example.com');
    expect(safeHref('mailto:a@example.com')).toBe('mailto:a@example.com');
    expect(safeHref('java\nscript:alert(1)')).toBeNull();
    expect(safeHref('//example.com')).toBeNull();
    expect(safeHref('#top')).toBeNull();
  });
});
