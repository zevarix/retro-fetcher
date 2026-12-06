// Render the preserved Handoff prototype; this is not native-app evidence.
const fs = require('node:fs');
const http = require('node:http');
const crypto = require('node:crypto');
const path = require('node:path');
const { chromium } = require(process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES
  ? path.join(process.env.CODEX_PRIMARY_RUNTIME_NODE_MODULES, 'playwright')
  : 'playwright');

async function main() {
  const sourcePath = process.argv[2] || path.resolve(__dirname, '..', 'original.html');
  const outputDirectory = process.argv[3] || __dirname;
  const source = fs.readFileSync(sourcePath);
  const sourceSha256 = crypto.createHash('sha256').update(source).digest('hex');
  if (sourceSha256 !== 'e6235a32c6a3a3813129d8a2a0dffe273a68970b9cf9743e3d2f15bd4e4c8a17') {
    throw new Error('The reference must match the preserved original.html.');
  }
  fs.mkdirSync(outputDirectory, { recursive: true });
  const server = http.createServer((_, response) => {
    response.setHeader('Content-Type', 'text/html; charset=utf-8');
    response.end(source);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  let browser;
  const captures = [];
  const pageErrors = [];
  try {
    browser = await chromium.launch({
      executablePath: process.env.CHROMIUM_PATH || '/usr/bin/chromium',
      headless: true,
      args: ['--no-sandbox'],
    });
    const page = await browser.newPage({
      viewport: { width: 1280, height: 800 },
      deviceScaleFactor: 1,
    });
    page.on('pageerror', error => pageErrors.push(String(error)));
    await page.route('**/*', route => route.request().url().startsWith('http://127.0.0.1:')
      ? route.continue() : route.abort());
    await page.goto(`http://127.0.0.1:${server.address().port}/`, { waitUntil: 'domcontentloaded' });
    await page.evaluate(() => document.fonts.ready);
    await page.evaluate(() => showScreen(9));
    for (const theme of ['light', 'dark']) {
      await page.evaluate(theme => {
        document.documentElement.setAttribute('data-theme', theme);
        syncThemeToggle();
      }, theme);
      for (const state of ['partial', 'full', 'empty']) {
        await page.locator(`[data-hstate="${state}"]`).click();
        const filename = `screen-09-${state}-${theme}.png`;
        await page.screenshot({
          path: path.join(outputDirectory, filename),
          fullPage: true,
          animations: 'disabled',
        });
        captures.push({
          filename,
          state,
          theme,
          displayedStatus: await page.locator('#handoff-status').innerText(),
        });
      }
    }
    if (pageErrors.length) throw new Error(pageErrors.join('\n'));
    const provenance = {
      source: 'docs/design/2026-12-05-catalog-desktop-redesign/original.html',
      sourceRef: '78a6611d4363eb670abad40ccf0ae7365d8265a3',
      sourceSha256,
      sourceBytes: source.length,
      viewport: '1280x800',
      deviceScaleFactor: 1,
      fullPage: true,
      renderer: 'Headless Chromium / Playwright',
      animations: 'Settled for still captures',
      fonts: 'Offline fallback; external requests blocked',
      referenceOnly: true,
      notes: [
        'Original HTML is unchanged; theme and state are selected through prototype controls.',
        'The prototype complete fixture still has three remaining rows. Native full readiness requires no remaining requested components.',
        'Native theme control belongs at bottom left and native Recheck remains available, as required by issue #150 and the reference README.',
      ],
      pageErrors,
      captures,
    };
    fs.writeFileSync(path.join(outputDirectory, 'handoff-reference-provenance.json'), JSON.stringify(provenance, null, 2) + '\n');
    console.log(JSON.stringify(provenance));
  } finally {
    if (browser) await browser.close();
    await new Promise(resolve => server.close(resolve));
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
