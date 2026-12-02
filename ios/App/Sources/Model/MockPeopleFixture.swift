// Written by ios/scripts/people-fixture.py from fixtures/kit/people_overview.json; run it after the fixture changes.
#if DEBUG

enum MockPeopleFixture {
    static let json = #"""
{
 "_doc": "docs/dev/plans/sharing.md, Mock fixture. Web and iOS mocks answer from this file.",
 "entries": [
  {
   "to": "everyone",
   "what": "skill:writing-plans"
  },
  {
   "to": "person:ana",
   "what": "claude@own"
  },
  {
   "to": "person:ana",
   "what": "git"
  },
  {
   "to": "person:ana",
   "what": "voice"
  },
  {
   "to": "person:ana",
   "what": "skill:humanizer"
  },
  {
   "to": "person:ana",
   "what": "vault:pass://v-team"
  },
  {
   "to": "person:ana",
   "what": "item:pass://v-agents/i-ghpat"
  },
  {
   "to": "project:vendetta",
   "what": "mcp:gateway"
  },
  {
   "to": "project:vendetta",
   "what": "vault:pass://v-agents"
  },
  {
   "to": "project:ana/pinebox",
   "what": "mcp:gateway"
  },
  {
   "to": "person:boris",
   "what": "claude"
  },
  {
   "to": "person:boris",
   "what": "git"
  },
  {
   "to": "person:boris",
   "what": "voice"
  },
  {
   "to": "person:cleo",
   "what": "claude"
  },
  {
   "to": "person:cleo",
   "what": "git"
  },
  {
   "to": "person:dana",
   "what": "claude"
  },
  {
   "to": "person:dana",
   "what": "git"
  },
  {
   "to": "person:dana",
   "what": "voice"
  },
  {
   "to": "host",
   "what": "claude@own"
  }
 ],
 "overview": {
  "me": {
   "name": "georgi",
   "display_name": "Georgi",
   "admin": true,
   "line": "3 projects · 1 shared with Ana",
   "projects": [
    {
     "name": "vendetta",
     "container": true,
     "state": "running",
     "shared_with": [
      {
       "person": "ana",
       "display_name": "Ana",
       "share": "s-vendetta-ana"
      }
     ]
    },
    {
     "name": "xdealer",
     "container": true,
     "state": "stopped",
     "shared_with": []
    },
    {
     "name": "dotfiles",
     "container": false,
     "folder": "~/projects/dotfiles",
     "shared_with": []
    }
   ]
  },
  "everyone": {
   "sharing": [
    {
     "what": "skill:writing-plans",
     "kind": "skill",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "sources": [
      "everyone"
     ],
     "here": true,
     "state": "ok",
     "restart": []
    }
   ],
   "line": "writing-plans"
  },
  "host": {
   "sharing": [
    {
     "what": "claude",
     "kind": "claude",
     "title": "Claude",
     "detail": "Your login, from this worker",
     "sources": [],
     "here": false,
     "always": true,
     "state": "ok",
     "restart": [],
     "login": {
      "uses": "own",
      "default": "coordinator",
      "choose": true,
      "here": "own"
     }
    }
   ]
  },
  "people": [
   {
    "name": "ana",
    "display_name": "Ana",
    "status": "online",
    "setup": null,
    "outdated": false,
    "master": true,
    "master_off_confirm": "Their Master stops and goes from their chats. Their Chats container stops with it; their other chats there can be resumed. Turning it on again starts a new Master.",
    "address": {
     "state": "live",
     "url": "https://vendetta-ana.example.ts.net/"
    },
    "fix": null,
    "account": "GitHub ana-k",
    "line": "Claude · Git · Voice · 4 more · 2 projects",
    "projects": [
     {
      "name": "pinebox",
      "owner": "ana",
      "shared_with_me": true,
      "share": "r-ana-pinebox",
      "state": "running"
     },
     {
      "name": "groceries",
      "owner": "ana",
      "shared_with_me": false,
      "state": "stopped"
     },
     {
      "name": "vendetta",
      "owner": "me",
      "share": "s-vendetta-ana",
      "state": "running"
     }
    ],
    "project_sharing": {
     "pinebox": [
      {
       "what": "claude@own",
       "kind": "claude",
       "title": "Claude",
       "detail": "Your login, from this worker",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": [],
       "login": {
        "uses": "own",
        "default": "coordinator",
        "choose": true
       }
      },
      {
       "what": "git",
       "kind": "git",
       "title": "Git",
       "detail": "git.example.dev, github.com",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "skill:humanizer",
       "kind": "skill",
       "title": "humanizer",
       "detail": "Remove signs of AI writing",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "skill:writing-plans",
       "kind": "skill",
       "title": "writing-plans",
       "detail": "Plans for multi-step work",
       "sources": [
        "everyone"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "mcp:gateway",
       "kind": "mcp",
       "title": "gateway",
       "detail": "Acts as you",
       "sources": [
        "project"
       ],
       "here": true,
       "state": "ok",
       "restart": []
      },
      {
       "what": "vault:pass://v-team",
       "kind": "vault",
       "title": "Team",
       "detail": "12 items",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "item:pass://v-agents/i-ghpat",
       "kind": "item",
       "title": "GitHub PAT",
       "detail": "Agents",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      }
     ],
     "groceries": [
      {
       "what": "claude@own",
       "kind": "claude",
       "title": "Claude",
       "detail": "Your login, from this worker",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": [],
       "login": {
        "uses": "own",
        "default": "coordinator",
        "choose": true
       }
      },
      {
       "what": "git",
       "kind": "git",
       "title": "Git",
       "detail": "git.example.dev, github.com",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "skill:humanizer",
       "kind": "skill",
       "title": "humanizer",
       "detail": "Remove signs of AI writing",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "skill:writing-plans",
       "kind": "skill",
       "title": "writing-plans",
       "detail": "Plans for multi-step work",
       "sources": [
        "everyone"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "vault:pass://v-team",
       "kind": "vault",
       "title": "Team",
       "detail": "12 items",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "item:pass://v-agents/i-ghpat",
       "kind": "item",
       "title": "GitHub PAT",
       "detail": "Agents",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      }
     ]
    },
    "sharing": [
     {
      "what": "claude@own",
      "kind": "claude",
      "title": "Claude",
      "detail": "Your login, from this worker",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": [],
      "login": {
       "uses": "own",
       "here": "own",
       "default": "coordinator",
       "choose": true
      }
     },
     {
      "what": "git",
      "kind": "git",
      "title": "Git",
      "detail": "git.example.dev, github.com",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "voice",
      "kind": "voice",
      "title": "Voice",
      "detail": "Transcription and reading aloud",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:humanizer",
      "kind": "skill",
      "title": "humanizer",
      "detail": "Remove signs of AI writing",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:writing-plans",
      "kind": "skill",
      "title": "writing-plans",
      "detail": "Plans for multi-step work",
      "sources": [
       "everyone"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "vault:pass://v-team",
      "kind": "vault",
      "title": "Team",
      "detail": "12 items",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "item:pass://v-agents/i-ghpat",
      "kind": "item",
      "title": "GitHub PAT",
      "detail": "Agents",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     }
    ]
   },
   {
    "name": "boris",
    "display_name": "Boris",
    "status": "online",
    "setup": null,
    "outdated": false,
    "master": true,
    "master_off_confirm": "Their Master stops and goes from their chats. Their Chats container stops with it; their other chats there can be resumed. Turning it on again starts a new Master.",
    "address": {
     "state": "fix",
     "url": "https://vendetta-boris.example.ts.net/"
    },
    "fix": {
     "title": "Fix Boris's address",
     "steps": [
      {
       "label": "Define the service in Tailscale",
       "detail": "Opens the admin console with the name filled in",
       "url": "https://login.tailscale.com/admin/services/new?name=vendetta-boris"
      },
      {
       "label": "Approve this computer as its host",
       "url": "https://login.tailscale.com/admin/services"
      },
      {
       "label": "Or approve every name at once",
       "detail": "Copies a policy snippet",
       "copy": "{\n  \"autoApprovers\": {\"services\": {\"svc:vendetta-boris\": [\"tag:vendetta\"]}}\n}"
      }
     ],
     "note": "Boris can use host.example.ts.net:8745 until then; Connect a device shows it."
    },
    "account": null,
    "line": "Claude · Git · Voice · 1 more · 1 project",
    "projects": [
     {
      "name": "shop",
      "owner": "boris",
      "shared_with_me": false,
      "state": "running"
     }
    ],
    "project_sharing": {
     "shop": [
      {
       "what": "claude",
       "kind": "claude",
       "title": "Claude",
       "detail": "Your login, from the coordinator",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": [],
       "login": {
        "uses": "coordinator",
        "default": "coordinator",
        "choose": true
       }
      },
      {
       "what": "git",
       "kind": "git",
       "title": "Git",
       "detail": "git.example.dev, github.com",
       "sources": [
        "person"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      },
      {
       "what": "skill:writing-plans",
       "kind": "skill",
       "title": "writing-plans",
       "detail": "Plans for multi-step work",
       "sources": [
        "everyone"
       ],
       "here": false,
       "state": "ok",
       "restart": []
      }
     ]
    },
    "sharing": [
     {
      "what": "claude",
      "kind": "claude",
      "title": "Claude",
      "detail": "Your login, from the coordinator",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": [],
      "login": {
       "uses": "coordinator",
       "default": "coordinator",
       "choose": true
      }
     },
     {
      "what": "git",
      "kind": "git",
      "title": "Git",
      "detail": "git.example.dev, github.com",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "voice",
      "kind": "voice",
      "title": "Voice",
      "detail": "Transcription and reading aloud",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:writing-plans",
      "kind": "skill",
      "title": "writing-plans",
      "detail": "Plans for multi-step work",
      "sources": [
       "everyone"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     }
    ]
   },
   {
    "name": "cleo",
    "display_name": "Cleo",
    "status": "offline",
    "setup": null,
    "outdated": true,
    "master": true,
    "master_off_confirm": "Their Master stops and goes from their chats. Their Chats container stops with it; their other chats there can be resumed. Turning it on again starts a new Master.",
    "address": {
     "state": "offline",
     "url": "https://vendetta-cleo.example.ts.net/"
    },
    "fix": null,
    "account": null,
    "line": "Claude · Git · writing-plans",
    "projects": [],
    "project_sharing": {},
    "sharing": [
     {
      "what": "claude",
      "kind": "claude",
      "title": "Claude",
      "detail": "Your login, from the coordinator",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": [],
      "login": {
       "uses": "coordinator",
       "default": "coordinator",
       "choose": true
      }
     },
     {
      "what": "git",
      "kind": "git",
      "title": "Git",
      "detail": "git.example.dev, github.com",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:writing-plans",
      "kind": "skill",
      "title": "writing-plans",
      "detail": "Plans for multi-step work",
      "sources": [
       "everyone"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     }
    ]
   },
   {
    "name": "dana",
    "display_name": "Dana",
    "status": "setting_up",
    "setup": {
     "job": "job-1",
     "step": "master",
     "state": "running"
    },
    "outdated": false,
    "master": true,
    "master_off_confirm": "Their Master stops and goes from their chats. Their Chats container stops with it; their other chats there can be resumed. Turning it on again starts a new Master.",
    "address": {
     "state": "offline",
     "url": "https://vendetta-dana.example.ts.net/"
    },
    "fix": null,
    "account": null,
    "line": "Claude · Git · Voice · 1 more",
    "projects": [],
    "project_sharing": {},
    "sharing": [
     {
      "what": "claude",
      "kind": "claude",
      "title": "Claude",
      "detail": "Your login, from the coordinator",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": [],
      "login": {
       "uses": "coordinator",
       "default": "coordinator",
       "choose": true
      }
     },
     {
      "what": "git",
      "kind": "git",
      "title": "Git",
      "detail": "git.example.dev, github.com",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "voice",
      "kind": "voice",
      "title": "Voice",
      "detail": "Transcription and reading aloud",
      "sources": [
       "person"
      ],
      "here": true,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:writing-plans",
      "kind": "skill",
      "title": "writing-plans",
      "detail": "Plans for multi-step work",
      "sources": [
       "everyone"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     }
    ]
   }
  ],
  "projects": {
   "vendetta": [
    {
     "what": "claude",
     "kind": "claude",
     "title": "Claude",
     "detail": "Your login, from the coordinator",
     "sources": [],
     "here": false,
     "always": true,
     "state": "ok",
     "restart": [],
     "login": {
      "uses": "coordinator",
      "default": "coordinator",
      "choose": true
     }
    },
    {
     "what": "skill:writing-plans",
     "kind": "skill",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "sources": [
      "everyone"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "mcp:gateway",
     "kind": "mcp",
     "title": "gateway",
     "detail": "Acts as you",
     "sources": [
      "project"
     ],
     "here": true,
     "state": "ok",
     "restart": []
    },
    {
     "what": "vault:pass://v-agents",
     "kind": "vault",
     "title": "Agents",
     "detail": "31 items",
     "sources": [
      "project"
     ],
     "here": true,
     "state": "ok",
     "restart": []
    }
   ],
   "xdealer": [
    {
     "what": "claude",
     "kind": "claude",
     "title": "Claude",
     "detail": "Your login, from the coordinator",
     "sources": [],
     "here": false,
     "always": true,
     "state": "ok",
     "restart": [],
     "login": {
      "uses": "coordinator",
      "default": "coordinator",
      "choose": true
     }
    },
    {
     "what": "skill:writing-plans",
     "kind": "skill",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "sources": [
      "everyone"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    }
   ]
  },
  "available": {
   "claude": true,
   "git": true,
   "voice": true,
   "skills": true,
   "passwords": true
  },
  "jobs": [
   {
    "id": "job-1",
    "kind": "people_add",
    "person": null,
    "target": "dana",
    "step": "master",
    "steps": [
     "record",
     "units",
     "folder",
     "worker",
     "serve",
     "ready",
     "image",
     "master"
    ],
    "state": "running",
    "started_ms": 1795000000000,
    "title": "Adding Dana"
   }
  ]
 },
 "sources": {
  "everyone": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "person:ana": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": true,
     "sources": [
      "person"
     ]
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Ana has one of the same name; it wins",
     "state": "own",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": true,
     "sources": [
      "person"
     ]
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "person:boris": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "person:cleo": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "project:vendetta": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": true,
     "sources": [
      "project"
     ]
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": true,
     "sources": [
      "project"
     ]
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "project:xdealer": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "project:ana/pinebox": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": true,
     "sources": [
      "person"
     ]
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": true,
     "sources": [
      "project"
     ]
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": true,
     "sources": [
      "person"
     ]
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "project:ana/groceries": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": true,
     "sources": [
      "person"
     ]
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": true,
     "sources": [
      "person"
     ]
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  },
  "project:boris/shop": {
   "skill": [
    {
     "what": "skill:humanizer",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:writing-plans",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "state": "ok",
     "on": true,
     "sources": [
      "everyone"
     ]
    },
    {
     "what": "skill:refero-design",
     "title": "refero-design",
     "detail": "UI design research",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:systematic-debugging",
     "title": "systematic-debugging",
     "detail": "Find the cause before fixing",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "skill:proton-pass",
     "title": "proton-pass",
     "detail": "",
     "state": "refused",
     "reason": "proton-pass/session.key is named like a credential or a database",
     "on": false,
     "sources": []
    }
   ],
   "mcp": [
    {
     "what": "mcp:gateway",
     "title": "gateway",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:brave",
     "title": "brave",
     "detail": "Acts as you",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "mcp:legacy-sse",
     "title": "legacy-sse",
     "detail": "Acts as you",
     "state": "refused",
     "on": false,
     "sources": [],
     "reason": "It uses the old SSE transport, which can't be shared"
    }
   ],
   "vault": [
    {
     "what": "vault:pass://v-team",
     "title": "Team",
     "detail": "12 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-agents",
     "title": "Agents",
     "detail": "31 items",
     "state": "ok",
     "on": false,
     "sources": []
    },
    {
     "what": "vault:pass://v-personal",
     "title": "Personal",
     "detail": "208 items",
     "state": "ok",
     "on": false,
     "sources": []
    }
   ]
  }
 },
 "search": [
  {
   "what": "item:pass://v-agents/i-ghpat",
   "title": "GitHub PAT",
   "detail": "Agents"
  },
  {
   "what": "item:pass://v-agents/i-npm",
   "title": "npm token",
   "detail": "Agents"
  },
  {
   "what": "item:pass://v-team/i-wifi",
   "title": "Office Wi-Fi",
   "detail": "Team"
  }
 ],
 "connect": {
  "ana": {
   "url": "https://vendetta-ana.example.ts.net/",
   "code": "K7Q-2MX",
   "qr": "https://vendetta-ana.example.ts.net/#pair=K7Q-2MX",
   "expires_ms": 1795000600000,
   "invite": "Open https://vendetta-ana.example.ts.net/ and enter K7Q-2MX."
  },
  "cleo": {
   "url": "https://vendetta-cleo.example.ts.net/",
   "code": "9QX-31A",
   "qr": "https://vendetta-cleo.example.ts.net/#pair=9QX-31A",
   "expires_ms": 1795000600000,
   "invite": "Open https://vendetta-cleo.example.ts.net/ and enter 9QX-31A."
  },
  "dana": {
   "url": "https://vendetta-dana.example.ts.net/",
   "code": "4F7-K2Q",
   "qr": "https://vendetta-dana.example.ts.net/#pair=4F7-K2Q",
   "expires_ms": 1795000600000,
   "invite": "Open https://vendetta-dana.example.ts.net/ and enter 4F7-K2Q."
  },
  "boris": {
   "url": "https://vendetta-boris.example.ts.net/",
   "code": "2MX-K7Q",
   "qr": "https://vendetta-boris.example.ts.net/#pair=2MX-K7Q",
   "expires_ms": 1795000600000,
   "invite": "Open https://vendetta-boris.example.ts.net/ and enter 2MX-K7Q.",
   "fallback_url": "https://host.example.ts.net:8745/"
  }
 },
 "person_view": {
  "me": {
   "name": "ana",
   "display_name": "Ana",
   "admin": false,
   "line": "2 projects · 1 shared with Georgi",
   "projects": [
    {
     "name": "pinebox",
     "container": true,
     "state": "running",
     "shared_with": [
      {
       "person": "georgi",
       "display_name": "Georgi",
       "share": "r-ana-pinebox"
      }
     ]
    },
    {
     "name": "groceries",
     "container": true,
     "state": "stopped",
     "shared_with": []
    }
   ]
  },
  "admin": {
   "name": "georgi",
   "display_name": "Georgi",
   "sharing": [
    {
     "what": "claude",
     "kind": "claude",
     "title": "Claude",
     "detail": "Your login, through you",
     "sources": [
      "person"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "git",
     "kind": "git",
     "title": "Git",
     "detail": "git.example.dev, github.com",
     "sources": [
      "person"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "voice",
     "kind": "voice",
     "title": "Voice",
     "detail": "Transcription and reading aloud",
     "sources": [
      "person"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "skill:humanizer",
     "kind": "skill",
     "title": "humanizer",
     "detail": "Remove signs of AI writing",
     "sources": [
      "person"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "skill:writing-plans",
     "kind": "skill",
     "title": "writing-plans",
     "detail": "Plans for multi-step work",
     "sources": [
      "everyone"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "vault:pass://v-team",
     "kind": "vault",
     "title": "Team",
     "detail": "12 items",
     "sources": [
      "person"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    },
    {
     "what": "item:pass://v-agents/i-ghpat",
     "kind": "item",
     "title": "GitHub PAT",
     "detail": "Agents",
     "sources": [
      "person"
     ],
     "here": false,
     "state": "ok",
     "restart": []
    }
   ],
   "project_sharing": {
    "pinebox": [
     {
      "what": "claude",
      "kind": "claude",
      "title": "Claude",
      "detail": "Your login, through you",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "git",
      "kind": "git",
      "title": "Git",
      "detail": "git.example.dev, github.com",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:humanizer",
      "kind": "skill",
      "title": "humanizer",
      "detail": "Remove signs of AI writing",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:writing-plans",
      "kind": "skill",
      "title": "writing-plans",
      "detail": "Plans for multi-step work",
      "sources": [
       "everyone"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "mcp:gateway",
      "kind": "mcp",
      "title": "gateway",
      "detail": "Acts as you",
      "sources": [
       "project"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "vault:pass://v-team",
      "kind": "vault",
      "title": "Team",
      "detail": "12 items",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "item:pass://v-agents/i-ghpat",
      "kind": "item",
      "title": "GitHub PAT",
      "detail": "Agents",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     }
    ],
    "groceries": [
     {
      "what": "claude",
      "kind": "claude",
      "title": "Claude",
      "detail": "Your login, through you",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "git",
      "kind": "git",
      "title": "Git",
      "detail": "git.example.dev, github.com",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:humanizer",
      "kind": "skill",
      "title": "humanizer",
      "detail": "Remove signs of AI writing",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "skill:writing-plans",
      "kind": "skill",
      "title": "writing-plans",
      "detail": "Plans for multi-step work",
      "sources": [
       "everyone"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "vault:pass://v-team",
      "kind": "vault",
      "title": "Team",
      "detail": "12 items",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     },
     {
      "what": "item:pass://v-agents/i-ghpat",
      "kind": "item",
      "title": "GitHub PAT",
      "detail": "Agents",
      "sources": [
       "person"
      ],
      "here": false,
      "state": "ok",
      "restart": []
     }
    ]
   }
  },
  "people": [
   {
    "name": "georgi",
    "display_name": "Georgi",
    "status": "online",
    "projects": [
     {
      "name": "vendetta",
      "owner": "georgi",
      "shared_with_me": true,
      "share": "s-vendetta-ana",
      "state": "running"
     }
    ]
   },
   {
    "name": "boris",
    "display_name": "Boris",
    "status": "online",
    "projects": []
   }
  ]
 }
}
"""#
}

#endif
