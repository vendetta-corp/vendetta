// Screenshots HTML files in headless Chrome. Argument: a JSON file listing
// { html, png, width, height, scale } jobs.
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
const modules = process.env.CAPTURE_NODE_MODULES || join(homedir(), 'projects/vendetta-wt/site-media/web/node_modules');
const require = createRequire(join(modules, 'x.js'));
const { chromium } = require('playwright');
const jobs = JSON.parse(readFileSync(process.argv[2], 'utf8'));
const browser = await chromium.launch({ executablePath: process.env.CAPTURE_CHROME || '/usr/bin/google-chrome-stable', headless: true });
const queue = jobs.slice();
async function lane() {
  let context = null, page = null, shape = '';
  for (let job = queue.shift(); job; job = queue.shift()) {
    const { html, png, width, height, scale = 2 } = job;
    const wanted = `${width}x${height}@${scale}`;
    if (wanted !== shape) {
      if (context) await context.close();
      context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: scale });
      page = await context.newPage();
      shape = wanted;
    }
    await page.goto('file://' + html);
    await page.evaluate(() => document.fonts.ready);
    // Fallback faces load on first use.
    await page.waitForTimeout(120);
    await page.screenshot({ path: png, clip: { x: 0, y: 0, width, height } });
  }
  if (context) await context.close();
}
await Promise.all(Array.from({ length: Math.min(4, jobs.length) }, lane));
await browser.close();
