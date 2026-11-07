// The system share sheet, where the browser has one; elsewhere nothing offers Share.

/** Whether this browser can share text to another app. */
export function canShare(): boolean {
  return typeof navigator !== "undefined" && typeof navigator.share === "function";
}

/** Shares text through the system sheet; closing the sheet is not an error. */
export function shareText(text: string): void {
  if (!canShare() || !text) return;
  navigator.share({ text }).catch(() => {});
}
