//! The constants every page shares: addresses, links, and the navigation.
export const SITE_URL = "https://vendetta.sh";
export const DOCS_URL = "https://docs.vendetta.sh";
/** The organisation isn't decided; this is the one place it is written. */
export const GITHUB_URL = "https://github.com/vendetta-sh/vendetta";
/** The public TestFlight link (external group "Public"). */
export const TESTFLIGHT_URL = "https://testflight.apple.com/join/qA6KMEuF";
/** Empty until there is an address for licence questions and vulnerability reports. */
export const CONTACT_EMAIL = "";

export const docs = (slug: string) => `${DOCS_URL}/${slug}/`;

export const INSTALL_COMMANDS = `git clone ${GITHUB_URL}.git
cd vendetta && bash install.sh
vendetta notify start
vendetta tui`;

export const nav = [
  { href: "/use-cases", label: "Use cases" },
  { href: "/features", label: "Features" },
  { href: DOCS_URL, label: "Docs" },
];

export const footer = [
  {
    title: "Product",
    links: [
      { href: "/features", label: "Features" },
      { href: "/tour", label: "Tour" },
      { href: "/install", label: "Install" },
      { href: "/pricing", label: "Pricing" },
      { href: "/plugins", label: "Plugins" },
      { href: "/changelog", label: "Changelog" },
    ],
  },
  {
    title: "Use cases",
    links: [
      { href: "/developers", label: "Developers" },
      { href: "/founders", label: "Founders" },
      { href: "/friends", label: "Friends" },
      { href: "/families", label: "Families" },
      { href: "/video", label: "Video review" },
      { href: "/use-cases", label: "All use cases" },
    ],
  },
  {
    title: "Docs",
    links: [
      { href: docs("start/install"), label: "Install guide" },
      { href: docs("guides/several-agents"), label: "Guides" },
      { href: docs("building/write-a-plugin"), label: "Write a plugin" },
      { href: "/security", label: "Security" },
    ],
  },
  {
    title: "Project",
    links: [
      { href: GITHUB_URL, label: "Source on GitHub" },
      { href: "/press", label: "Press" },
      { href: "/privacy", label: "Privacy" },
      { href: "/licence", label: "Licence" },
    ],
  },
];

/** Stars on GitHub, only when asked for: the repository isn't public yet. */
export async function githubStars(): Promise<string | undefined> {
  if (!process.env.GITHUB_STARS) return undefined;
  try {
    const repo = GITHUB_URL.replace("https://github.com/", "");
    const response = await fetch(`https://api.github.com/repos/${repo}`, {
      signal: AbortSignal.timeout(5000),
      headers: { "user-agent": "site-build" },
    });
    if (!response.ok) return undefined;
    const count = (await response.json()).stargazers_count;
    if (typeof count !== "number") return undefined;
    return count >= 1000 ? `${(count / 1000).toFixed(1)}k` : String(count);
  } catch {
    return undefined;
  }
}
