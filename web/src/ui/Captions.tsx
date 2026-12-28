// Captions drawn by the app over any <video>, from the track the owner turned
// on for that video, and the CC menu that turns one on. Off unless chosen.
import { Captions as CaptionsIcon, CaptionsOff } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { captionText, trackTitle, tracks } from "../kit/vtt";
import type * as Wire from "../kit/wire";
import { store, useApp } from "../model/store";
import { useSubtitles } from "../model/subtitles";
import { cx, Menu, useMenu } from "./common";
import "../styles/subs.css";

type Video = { id: string; subtitles?: Wire.Subtitle[] };

/** A video element's play head in milliseconds: every frame while it plays, and on each seek. */
export function useVideoClock(video: HTMLMediaElement | null | undefined): number {
  const [ms, setMs] = useState(0);
  useEffect(() => {
    if (!video) return;
    let frame = 0;
    const read = () => setMs(Math.round(video.currentTime * 1000));
    const tick = () => {
      read();
      frame = video.paused || video.ended ? 0 : requestAnimationFrame(tick);
    };
    const play = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(tick);
    };
    const events = ["seeked", "timeupdate", "loadedmetadata", "pause"] as const;
    for (const name of events) video.addEventListener(name, read);
    video.addEventListener("play", play);
    read();
    if (!video.paused) play();
    return () => {
      cancelAnimationFrame(frame);
      for (const name of events) video.removeEventListener(name, read);
      video.removeEventListener("play", play);
    };
  }, [video]);
  return ms;
}

/**
 * The cues of the track the owner turned on, at `ms`, laid over the video:
 * put it inside the video's positioned box. Nothing while off.
 */
export function Captions({ video, ms, compact, lift, flow }: { video: Video; ms: number; compact?: boolean; lift?: number; flow?: boolean }) {
  const subtitles = useSubtitles(store.subtitles);
  const track = subtitles.chosen(video);
  const online = useApp((s) => s.isOnline);
  useEffect(() => {
    if (track) void subtitles.load(track);
  }, [subtitles, track, online]);
  const text = track ? captionText(subtitles.captions[track.id], ms) : undefined;
  if (!text) return null;
  return (
    <div className={cx("captions", compact && "captions--compact", flow && "captions--flow")} style={lift ? { bottom: lift } : undefined} aria-live="off">
      <span className="captions__text" data-testid="captions">
        {text}
      </span>
    </div>
  );
}

/** Captions over a video element, following its play head. */
export function VideoCaptions({ video, element, compact, lift }: { video: Video; element: HTMLMediaElement | null | undefined; compact?: boolean; lift?: number }) {
  const ms = useVideoClock(element);
  return <Captions video={video} ms={ms} compact={compact} lift={lift} />;
}

/** CC: off, or one of the video's tracks; the choice stays for that video in this browser. Nothing for a video without tracks. */
export function CaptionMenu({ video, className }: { video: Video; className?: string }) {
  const subtitles = useSubtitles(store.subtitles);
  const menu = useMenu();
  const button = useRef<HTMLButtonElement>(null);
  const list = tracks(video);
  if (!list.length) return null;
  const chosen = subtitles.chosen(video);
  const items = [
    { label: "Off", selected: !chosen, onSelect: () => subtitles.choose(video, undefined) },
    ...list.map((track) => ({ label: trackTitle(track), selected: chosen?.id === track.id, onSelect: () => subtitles.choose(video, track) })),
  ];
  return (
    <>
      <button
        ref={button}
        type="button"
        className={cx("caption-menu", chosen && "is-on", className)}
        aria-label={chosen ? `Captions, ${trackTitle(chosen)}` : "Captions off"}
        title={chosen ? `Captions: ${trackTitle(chosen)}` : "Captions"}
        aria-haspopup="menu"
        aria-expanded={menu.open}
        onClick={menu.fromButton}
      >
        {chosen ? <CaptionsIcon size={16} aria-hidden /> : <CaptionsOff size={16} aria-hidden />}
      </button>
      {menu.at && <Menu items={items} at={menu.at} onClose={menu.close} within={button.current?.closest("dialog, .viewer, .mark-editor")} />}
    </>
  );
}
