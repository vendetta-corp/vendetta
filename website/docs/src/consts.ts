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
/** Empty until there is a public TestFlight link. */
export const TESTFLIGHT_URL = "";

/** Where clips and stills are served from; point it at the site's dev server for previews. */
export const MEDIA_BASE = (process.env.MEDIA_BASE ?? SITE_URL).replace(/\/$/, "");
