// Copies what the site serves from elsewhere: the logo for the press kit, a square favicon, and
// the one-line install script (integrations/get.sh) as /install.sh. Checks the README carries
// the install page's agent prompt word for word.
import fs from "node:fs";
import path from "node:path";

const logo = fs.readFileSync(path.resolve("../shared/logo.svg"), "utf8");
fs.mkdirSync("public/press", { recursive: true });
fs.writeFileSync("public/press/vendetta-logo.svg", logo);

// The logo is 98x64; a favicon needs a square box, so the same drawing is centred in 98x98.
const favicon = logo
  .replace('viewBox="0 0 98 64"', 'viewBox="-6 -23 110 110"')
  .replace(' width="98" height="64"', "");
if (favicon === logo) throw new Error("shared/logo.svg changed shape; update sync-shared.mjs");
fs.writeFileSync("public/favicon.svg", favicon);

fs.copyFileSync(path.resolve("../../integrations/get.sh"), "public/install.sh");

const prompt = fs.readFileSync(path.resolve("../shared/agent-install-prompt.txt"), "utf8").trimEnd();
const readme = fs.readFileSync(path.resolve("../../README.md"), "utf8");
if (!readme.includes("```text\n" + prompt + "\n```")) {
  throw new Error("README.md's agent install prompt differs from website/shared/agent-install-prompt.txt; copy it there");
}
