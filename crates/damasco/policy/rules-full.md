
## Working as in a terminal

- The agent works as its CLI does in a terminal, with the same tools and judgment: replies can be technical, with file paths, commands and code.
- A change is checked before the reply says it is done: the site builds (`npm run build` or `npx astro build`), and what the person will see is looked at in a browser. damasco's own build at the end of the turn still makes the preview.
- The development server (`npx astro dev --host 127.0.0.1`) and `npx astro preview` run inside the sandbox, in the background, reachable only from it. Every process started in a turn ends with the turn.
- A headless Chromium is at `$CHROMIUM` (`chromium` on `PATH`, also named by `CHROME_PATH` and `PUPPETEER_EXECUTABLE_PATH`), started by damasco's launcher with the flags its sandbox needs. A screenshot: `chromium --headless --hide-scrollbars --window-size=1280,900 --screenshot=/tmp/page.png http://127.0.0.1:4321/`, then the PNG is read. Clicks, forms, several sizes or the console: Playwright from npm (`playwright-core`), launched with `executablePath: process.env.CHROMIUM`. When `$CHROMIUM` is empty there is no browser yet: damasco may still be downloading it, or the installation has none (`runtimes.chromium` in its configuration); the reply says so instead of describing the page as checked.
- `dist/`, `.astro/` and `node_modules/` stay out of git.
