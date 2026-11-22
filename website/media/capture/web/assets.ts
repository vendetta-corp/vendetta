// What the worlds' agents send: a screenshot of atlas-web's checkout, Lena's rough cut
// (from this site's own clips), and a sound effect. Run after the first clips exist:
//   bun media/capture/web/assets.ts
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { PUBLIC, WORLDS, launch } from "./lib";

const out = join(WORLDS, "assets");
const ff = (...args: string[]) => execFileSync("nice", ["-n", "15", "ffmpeg", "-y", "-v", "error", ...args]);

// atlas-web's new checkout, as its agent's screenshot of the page it built.
const checkout = `<!doctype html><meta charset="utf-8"><style>
*{box-sizing:border-box}body{margin:0;font:15px/1.45 "IBM Plex Sans",system-ui,sans-serif;background:#f6f5f2;color:#1c1b19}
header{display:flex;justify-content:space-between;align-items:center;padding:18px 40px;background:#fff;border-bottom:1px solid #e4e1da}
.logo{font-weight:600;font-size:18px;letter-spacing:.02em;padding-left:2px}.steps{color:#77736a;font-size:13px}
main{display:grid;grid-template-columns:1.25fr 1fr;gap:32px;max-width:1040px;margin:36px auto;padding:0 40px}
h1{font-size:24px;margin:0 0 20px;font-weight:600}label{display:block;font-size:12px;color:#77736a;margin:14px 0 5px}
.in{border:1px solid #d5d1c8;background:#fff;border-radius:6px;padding:10px 12px;height:42px}.row{display:grid;grid-template-columns:1fr 1fr;gap:12px}
.card{background:#fff;border:1px solid #e4e1da;border-radius:8px;padding:22px}.item{display:flex;justify-content:space-between;padding:9px 0;border-bottom:1px solid #eeebe4}
.total{display:flex;justify-content:space-between;font-weight:600;font-size:17px;padding-top:14px}.pay{margin-top:18px;background:#1c1b19;color:#fff;text-align:center;border-radius:6px;padding:13px;font-weight:500}
.note{font-size:12px;color:#77736a;margin-top:10px;text-align:center}.sw{width:38px;height:38px;border-radius:6px;background:#c9b8a0;display:inline-block;vertical-align:middle;margin-right:10px}
</style><header><div class="logo">ATLAS GOODS</div><div class="steps">Cart · <b>Checkout</b> · Done</div></header>
<main><section><h1>Checkout</h1><label>Email</label><div class="in">mara@atlas.example</div>
<div class="row"><div><label>First name</label><div class="in">Mara</div></div><div><label>Last name</label><div class="in">Keller</div></div></div>
<label>Address</label><div class="in">Lindenweg 14</div><div class="row"><div><label>Postcode</label><div class="in">10435</div></div><div><label>City</label><div class="in">Berlin</div></div></div>
<label>Card</label><div class="in">4242 4242 4242 4242 &nbsp; 08/29</div></section>
<aside class="card"><div class="item"><span><i class="sw"></i>Canvas tote</span><span>€ 38.00</span></div><div class="item"><span><i class="sw" style="background:#8fa3a8"></i>Enamel mug × 2</span><span>€ 29.00</span></div>
<div class="item"><span>Shipping</span><span>€ 4.90</span></div><div class="total"><span>Total</span><span>€ 71.09</span></div><div class="pay">Pay € 71.90</div><div class="note">Arrives Thursday 19 November</div></aside></main>`;
const browser = await launch();
const ctx = await browser.newContext({ viewport: { width: 1120, height: 700 }, deviceScaleFactor: 1.5 });
const page = await ctx.newPage();
await page.setContent(checkout);
await page.screenshot({ path: join(out, "checkout.png") });
await browser.close();

// Lena's rough cut: three of this site's clips, 16:9, with a title card, 21 seconds.
const clip = (name: string) => join(PUBLIC, `${name}.mp4`);
ff(
  "-f", "lavfi", "-t", "3", "-i", "color=c=0x101114:s=1280x720:r=30",
  "-t", "9", "-i", clip("overview-answer"), "-t", "9", "-i", clip("chooser-jump"),
  "-filter_complex",
  "[0:v]drawtext=text='Northwind':fontcolor=white:fontsize=64:x=(w-text_w)/2:y=(h-text_h)/2-20,drawtext=text='Launch film, cut 3':fontcolor=0x9a9aa2:fontsize=28:x=(w-text_w)/2:y=(h-text_h)/2+50,format=yuv420p[a];" +
    "[1:v]scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2:color=0x101114,fps=30,format=yuv420p[b];" +
    "[2:v]scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2:color=0x101114,fps=30,format=yuv420p[c];[a][b][c]concat=n=3:v=1[v]",
  "-map", "[v]", "-c:v", "libx264", "-profile:v", "main", "-crf", "27", "-g", "15", "-movflags", "+faststart", "-an", join(out, "cut-3.mp4"),
);

// A whoosh with a click on its tail: noise through a sweeping filter, 2.6 seconds.
ff("-f", "lavfi", "-i", "anoisesrc=d=2.6:c=pink:a=0.9,afade=t=in:d=1.1:curve=exp,afade=t=out:st=1.5:d=1.0,highpass=f=300,lowpass=f=5200", "-f", "lavfi", "-i", "sine=f=1800:d=0.09,adelay=1500|1500,volume=1.6", "-filter_complex", "[0][1]amix=inputs=2:normalize=0", "-ar", "44100", "-ac", "1", join(out, "whoosh-2.wav"));
console.log("assets made");
process.exit(0);
