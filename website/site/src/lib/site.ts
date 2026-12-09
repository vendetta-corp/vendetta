//! The constants every page shares: addresses, links, and the navigation.
export const SITE_URL = "https://vendetta.sh";
export const DOCS_URL = "https://docs.vendetta.sh";
/** The public TestFlight link (external group "Public"). */
export const TESTFLIGHT_URL = "https://testflight.apple.com/join/qA6KMEuF";
/** Empty until there is an address for licence questions and vulnerability reports. */
export const CONTACT_EMAIL = "";

/** The public repository. */
export const SOURCE_URL = "https://github.com/vendetta-corp/vendetta";

export const docs = (slug: string) => `${DOCS_URL}/${slug}/`;

/** The one-line install: integrations/get.sh, served as /install.sh. */
export const INSTALL_SCRIPT = "curl -fsSL https://vendetta.sh/install.sh | bash";

export const INSTALL_COMMANDS = `${INSTALL_SCRIPT}
vendetta tui`;

export const nav = [
  { href: "/use-cases", label: "Use cases" },
  { href: "/#features", label: "Features" },
  { href: "/plugins", label: "Plugins" },
  { href: "/workflows", label: "Workflows" },
  { href: DOCS_URL, label: "Docs" },
];

export const footer = [
  {
    title: "Product",
    links: [
      { href: "/#features", label: "Features" },
      { href: "/install", label: "Install" },
      { href: "/plugins", label: "Plugins" },
      { href: "/workflows", label: "Workflows" },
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
      { href: SOURCE_URL, label: "Source" },
      { href: "/press", label: "Press" },
      { href: "/privacy", label: "Privacy" },
      { href: "/licence", label: "Licence" },
    ],
  },
];
