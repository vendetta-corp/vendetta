// Agents' interactive pages: which page a blob is, a chat's pins, what a page
// sent and the agent's answer, and the document a page runs in.
import { type Message, type Pin, isBlank } from "./models";
import * as kit from "./rust";
import { PAGE_SCROLL } from "./pageScroll";

/** A page's saved state is at most this many bytes of JSON. */
export const PAGE_STATE_LIMIT = 256 * 1024;

/** How long after the owner's tap or key press a page may send. */
export const PAGE_SEND_WINDOW = 5_000;

/** A page's name, its file name without `.html`, which its pin keeps as the agent rewrites it. */
export function pageName(blob: { fileName?: string }): string | undefined {
  return blob.fileName?.replace(/\.html$/, "") || undefined;
}

/** The page's `<title>`, or else its file name made readable, by the kit. */
export const pageTitle = (html: string, fileName = "Page"): string => kit.pageTitle(html, fileName);

/** This page's pin in a chat, by the kit: the same blob, or a later version of the same page file. */
export function pinOf(pins: Pin[] | undefined, blob: { id: string; fileName?: string }): Pin | undefined {
  if (!pins?.length) return undefined;
  const at = kit.pagePin(JSON.stringify(pins.map((p) => ({ blob: p.blob, page: p.page }))), blob.id, blob.fileName ?? "");
  return at === undefined ? undefined : pins[at];
}

/**
 * The page a link in a message names, by the kit: a `file://` link's `.html`
 * file, or a server's own address with `?page=`.
 */
export function pageLinkTarget(href: string): { name: string; web: boolean; origin?: string } | undefined {
  const name = kit.pageLinkName(href);
  if (!name) return undefined;
  const url = URL.parse(href.trim());
  if (!url) return undefined;
  return url.protocol === "file:" ? { name, web: false } : { name, web: true, origin: url.origin };
}

/** What `open` answers for a page by name: its current blob, title, and chat, if it has one, and what the viewer says beside it. */
export interface OpenedPage {
  name: string;
  blob: string;
  title: string;
  /** The chat it was sent in; `null` when none, so it cannot send. */
  topic: string | null;
  note: string | null;
}

export function parseOpened(name: string, value: unknown): OpenedPage | undefined {
  const read = JSON.parse(kit.pageOpened(name, JSON.stringify(value ?? null))) as Omit<OpenedPage, "name"> | null;
  return read ? { name, ...read } : undefined;
}

/** Pins newest first, as the strip lists them. */
export function newestFirst(pins: Pin[]): Pin[] {
  return pins.slice().reverse();
}

/** What the agent made of a message sent from a page, as iOS's `PageReply`. */
export type PageReply =
  /** Nothing yet. */
  | { kind: "waiting" }
  /** The turn is running; its newest line, when it has said more than thinking. */
  | { kind: "working"; line?: string }
  /** A question waiting for the owner. */
  | { kind: "question"; message: Message }
  /** The final reply, or a notice such as a refusal. */
  | { kind: "reply"; message: Message };

/** What a page sent and the agent's answer so far, from the chat's messages. */
export interface Exchange {
  /** The message as the chat holds it: sending, then delivered. */
  sent?: Message;
  reply: PageReply;
}

/** A question menu that takes no more answers. */
const resolvedQuestion = (m: Message): boolean => m.format === "question" && !!m.question && (m.question.resolved === true || m.buttons.length === 0);

/**
 * The exchange a page started with the message sent under `clientId`: every
 * agent message after it, oldest first, without transcript copies, read by the
 * shared kit; alerts, timers, blank messages, and questions that take no more
 * answers are not the answer.
 */
export function exchange(list: Message[], clientId: string): Exchange {
  const index = list.findLastIndex((m) => m.from === "owner" && m.clientId === clientId);
  if (index < 0) return { reply: { kind: "waiting" } };
  const replies = list.slice(index + 1).filter((m) => m.from === "agent" && !m.history);
  const facts = replies.map((m) => ({ skip: !!m.alert || !!m.timer || isBlank(m) || resolvedQuestion(m), format: m.format, responses: m.responses ?? [], thinking: m.thinking ?? [] }));
  const read = JSON.parse(kit.pageReply(JSON.stringify(facts))) as { kind: PageReply["kind"]; index: number | null; line: string | null };
  const reply: PageReply =
    read.kind === "working" ? { kind: "working", ...(read.line !== null ? { line: read.line } : {}) } : (read.kind === "question" || read.kind === "reply") && read.index !== null ? { kind: read.kind, message: replies[read.index] } : { kind: "waiting" };
  return { sent: list[index], reply };
}

/** What the panel says while the agent has said nothing: how the send went. */
export function waitingText(sent: Message | undefined): string {
  return kit.pageWaitingText(sent?.delivery, sent?.reason);
}


/** Whether a page's value fits as saved state: JSON, and small enough. */
export function stateProblem(value: unknown): string | undefined {
  let text: string | undefined;
  try {
    text = JSON.stringify(value);
  } catch {
    return "The page's state must be plain JSON";
  }
  if (text === undefined) return "The page's state must be plain JSON";
  if (new TextEncoder().encode(text).length > PAGE_STATE_LIMIT) return "The page's state is larger than 256 KiB";
  return undefined;
}

const PAGE_POLICY = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; form-action 'none'";

/**
 * The script every page runs first. It offers `vendetta.send(text)` and
 * `vendetta.state` (`load`, `save`, and `onchange`, which the host calls with
 * each new saved value it hears of), and keeps the `webkit.messageHandlers.vendetta` handler
 * the skill used. Requests travel on a private channel the page's own code
 * never sees: the script removes itself before the page runs, so the token
 * that opened the channel is gone too. A send counts only within five
 * seconds of the owner's own click or key press on the page. It reports the
 * page's height once the frame has a width: a frame not yet laid out is 0 px
 * wide, and the page would measure every word on a line of its own. It
 * says when the page's code may have scrolled the chat around it without the owner's
 * press (`PAGE_SCROLL`), so the host can put it back. It says once it is drawn (`shown`), its
 * saved state read if it asked for it by then, and refuses a save until a load it asked for has
 * answered: a press before that would write an empty page over what was saved. It
 * clicks what the owner pressed when the host got that press instead of it (`press`). Until the
 * host says that the page is `seen`, no key reaches it, nor one held since: its code may take the
 * focus. Nor does a press that began before it could: a finger down on the cover clicks what is
 * under it as it lifts. The host says so when it got the start of one on the page itself (`began`). It runs in strict mode and keeps its own copies of the browser functions it uses.
 */
export function pageScript(token: string): string {
  return `(function(){"use strict";
var token=${JSON.stringify(token)},window_=${PAGE_SEND_WINDOW},channel=new MessageChannel(),port=channel.port1,seq=0,waiting={},touched=0,seen=false,fresh=false,began=false;
var now=Date.now,apply=Reflect.apply,own=Object.hasOwn,post=MessagePort.prototype.postMessage,read=Object.getOwnPropertyDescriptor(MessageEvent.prototype,"data").get;
function tell(m){apply(post,port,[m])}
var me=document.currentScript;if(me&&me.parentNode)me.parentNode.removeChild(me);
parent.postMessage({vendettaPage:token,kind:"hello"},"*",[channel.port2]);
["keydown","keypress","keyup"].forEach(function(kind){addEventListener(kind,function(e){if(!e.isTrusted)return;if(seen&&kind==="keydown"&&!e.repeat)fresh=true;if(!fresh){e.preventDefault();e.stopImmediatePropagation()}},true)});
addEventListener("pointerdown",function(e){if(e.isTrusted)began=true},true);
["pointerup","touchend","mousedown","mouseup","click"].forEach(function(kind){addEventListener(kind,function(e){if(!e.isTrusted||began||kind==="click"&&!e.pointerType)return;if(e.cancelable)e.preventDefault();e.stopImmediatePropagation()},true)});
function note(e){if(e.isTrusted)touched=now()}
addEventListener("click",note,true);addEventListener("keydown",note,true);${PAGE_SCROLL}var listeners=[];
port.onmessage=function(e){var d=apply(read,e,[]),method=own(d,"method")?d.method:"";if(method==="state"){listeners.slice().forEach(function(f){try{f(d.value===undefined?null:d.value)}catch(err){console.error(err)}});return}if(method==="press"){press(d.x,d.y);return}if(method==="seen"){seen=true;return}if(method==="began"){began=true;return}var w=waiting[d.id];if(!w)return;delete waiting[d.id];if(d.ok)w.resolve(d.value===undefined?null:d.value);else w.reject(new Error(d.message||"Vendetta refused it"))};
function press(x,y){var at=document.elementFromPoint(x,y);touched=now();if(!at)return;var f=at.closest("a[href],button,input,select,textarea,[tabindex],[contenteditable]");if(f)f.focus({preventScroll:true});if(at.click)at.click();else at.dispatchEvent(new MouseEvent("click",{bubbles:true,cancelable:true,clientX:x,clientY:y}))}
function call(method,fields){return new Promise(function(resolve,reject){var id=String(++seq);waiting[id]={resolve:resolve,reject:reject};var m={id:id,method:method};for(var k in fields)if(own(fields,k))m[k]=fields[k];tell(m)})}
function send(text){
if(typeof text!=="string"||!text.trim())return Promise.reject(new Error("vendetta.send needs text"));
if(!touched||now()-touched>window_)return Promise.reject(new Error("vendetta.send works only within 5 seconds of a tap or key press on the page"));
return call("send",{text:text});
}
function save(value){if(asked&&!loaded)return Promise.reject(new Error("The page's saved state has not loaded yet"));var json;try{json=JSON.stringify(value)}catch(e){return Promise.reject(new Error("vendetta.state.save takes plain JSON"))}if(json===undefined)return Promise.reject(new Error("vendetta.state.save takes plain JSON"));return call("save",{json:json})}
var asked=false,settled=false,loaded=false,drawn=false,told=false;
function load(){asked=true;var c=call("load",{});c.then(function(){settled=loaded=true;shown()},function(){settled=true;shown()});return c}
function onchange(f){if(typeof f!=="function")throw new TypeError("vendetta.state.onchange takes a function");listeners.push(f);return function(){var i=listeners.indexOf(f);if(i>=0)listeners.splice(i,1)}}
var api={send:send,state:Object.freeze({load:load,save:save,onchange:onchange})};
window.vendetta=Object.freeze(api);
var handler={postMessage:function(m){if(m&&typeof m.reply==="string")send(m.reply).catch(function(e){console.warn(e.message)})}};
try{var webkit=window.webkit||(window.webkit={}),handlers=webkit.messageHandlers||(webkit.messageHandlers={});handlers.vendetta=handler}catch(e){}
function size(){if(!innerWidth)return;tell({method:"height",height:Math.ceil(document.documentElement.getBoundingClientRect().height)})}
document.addEventListener("click",function(e){var a=e.target&&e.target.closest&&e.target.closest("a[href]");if(!a)return;var h=a.getAttribute("href");if(/^(https?|mailto|tel):/i.test(h)){if(a instanceof HTMLAnchorElement){a.target="_blank";a.rel="noopener noreferrer"}return}e.preventDefault();if(h.charAt(0)==="#"){var t=target(h);if(t===document.documentElement)scrollTo(0,0);else if(t)t.scrollIntoView()}},true);
document.addEventListener("submit",function(e){var b=e.submitter,m=b&&b.getAttribute("formmethod")||Element.prototype.getAttribute.call(e.target,"method")||"";if(m.toLowerCase()!=="dialog")e.preventDefault()},true);
addEventListener("load",function(){size();new ResizeObserver(size).observe(document.documentElement)});
function shown(){if(told||!drawn||asked&&!settled)return;told=true;tell({method:"shown"})}
function draw(){drawn=true;shown()}
try{new PerformanceObserver(function(l,o){o.disconnect();draw()}).observe({type:"paint",buffered:true})}catch(e){addEventListener("load",draw)}
})();`;
}

/**
 * A page as it runs: sandboxed with no network, an opaque origin, inline code
 * only, and the script above, then `first`, ahead of anything the page has.
 */
export function pageDocument(html: string, token: string, first = ""): string {
  const head = `<meta http-equiv="Content-Security-Policy" content="${PAGE_POLICY}"><script>${pageScript(token)}</script>${first}`;
  // `<head>`, never `<header>`.
  if (/<head(\s[^>]*)?>/i.test(html)) return html.replace(/<head(\s[^>]*)?>/i, (m) => m + head);
  if (/<html(\s[^>]*)?>/i.test(html)) return html.replace(/<html(\s[^>]*)?>/i, (m) => `${m}<head>${head}</head>`);
  return `<!doctype html><html><head>${head}</head><body>${html}</body></html>`;
}
