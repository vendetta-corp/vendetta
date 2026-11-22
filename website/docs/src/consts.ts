// The addresses every page and script uses. Change them here only.

/** The product's repository. The org isn't decided (CONTRACT.md). */
export const REPO = "https://github.com/vendetta-sh/vendetta";
/** Branch that "Edit this page" and links to unpublished files point at. */
export const REPO_BRANCH = "main";
/** The repository holding this site, for "Edit this page" on pages written here. */
export const SITE_REPO = "https://github.com/vendetta-sh/vendetta-site";

export const SITE_URL = "https://vendetta.sh";
export const DOCS_URL = "https://docs.vendetta.sh";
export const INSTALL_URL = `${SITE_URL}/install`;
/** The public TestFlight link (external group "Public"). */
export const TESTFLIGHT_URL = "https://testflight.apple.com/join/qA6KMEuF";

const mediaBase = process.env.MEDIA_BASE ?? SITE_URL;
/** The folder that holds `media/`, when MEDIA_BASE names one on this computer instead of an address. */
export const MEDIA_DIR = /^https?:\/\//.test(mediaBase) ? undefined : mediaBase;
/** Where clips and stills are served from. With a local folder, this site serves them itself at /media/. */
export const MEDIA_BASE = MEDIA_DIR === undefined ? mediaBase.replace(/\/$/, "") : "";

/** Shown beside "Docs" in the header. */
export const DOCS_VERSION = "0.9";
