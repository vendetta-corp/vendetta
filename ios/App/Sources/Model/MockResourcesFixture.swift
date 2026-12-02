// Written by ios/scripts/resources-fixture.py from tests/fixtures/resources-*.json; run it after they change.
#if DEBUG

enum MockResourcesFixture {
    /// tests/fixtures/resources-page.json
    static let page = #"""
{
  "nodes": {
    "agents:arch": {
      "columns": [
        {
          "label": "Agent"
        },
        {
          "label": "Project",
          "narrow": false
        },
        {
          "align": "end",
          "label": "CPU"
        },
        {
          "align": "end",
          "label": "Memory"
        }
      ],
      "empty": "No agent in a scope",
      "kind": "table",
      "rows": [
        {
          "cells": [
            "Fix the login flow",
            {
              "faint": true,
              "text": "vendetta"
            },
            "13%",
            "3.3 GiB"
          ]
        },
        {
          "cells": [
            "Resources plugin",
            {
              "faint": true,
              "text": "vendetta"
            },
            "6%",
            "1.1 GiB"
          ]
        },
        {
          "cells": [
            "Invoice export",
            {
              "faint": true,
              "text": "billing"
            },
            "0%",
            "612 MiB"
          ]
        },
        {
          "cells": [
            "Master",
            {
              "faint": true,
              "text": "Chats"
            },
            "0%",
            "402 MiB"
          ]
        }
      ],
      "title": "Agents"
    },
    "agents:edge": {
      "columns": [
        {
          "label": "Agent"
        },
        {
          "label": "Project",
          "narrow": false
        },
        {
          "align": "end",
          "label": "CPU"
        },
        {
          "align": "end",
          "label": "Memory"
        }
      ],
      "empty": "No agent in a scope",
      "kind": "table",
      "rows": [],
      "title": "Agents"
    },
    "cores:arch": {
      "kind": "sparkline",
      "max": 100,
      "points": [
        92.0,
        88.0,
        97.0,
        41.0,
        99.0,
        95.0,
        87.0,
        90.0,
        93.0,
        62.0,
        96.0,
        91.0,
        89.0,
        97.0,
        85.0,
        94.0
      ],
      "style": "bars",
      "text": "15 of 16 busy",
      "title": "Cores"
    },
    "cores:edge": {
      "kind": "sparkline",
      "max": 100,
      "points": [
        12.0,
        6.0,
        9.0,
        4.0
      ],
      "style": "bars",
      "text": "0 of 4 busy",
      "title": "Cores"
    },
    "g:arch:cpu": {
      "kind": "meter",
      "style": "compact",
      "text": "91%",
      "title": "CPU",
      "tone": "ask",
      "value": 0.91
    },
    "g:arch:disk": {
      "kind": "meter",
      "style": "compact",
      "text": "97%",
      "title": "Disk",
      "tone": "ask",
      "value": 0.971
    },
    "g:arch:mem": {
      "kind": "meter",
      "style": "compact",
      "text": "92%",
      "title": "RAM",
      "tone": "ask",
      "value": 0.919
    },
    "g:edge:cpu": {
      "kind": "meter",
      "style": "compact",
      "text": "8%",
      "title": "CPU",
      "value": 0.08
    },
    "g:edge:disk": {
      "kind": "meter",
      "style": "compact",
      "text": "25%",
      "title": "Disk",
      "value": 0.248
    },
    "g:edge:mem": {
      "kind": "meter",
      "style": "compact",
      "text": "40%",
      "title": "RAM",
      "value": 0.403
    },
    "head": {
      "kind": "header",
      "subtitle": "4 hosts · 1 needs attention",
      "title": "Resources"
    },
    "history:arch": {
      "children": [
        "s:arch:cpu",
        "s:arch:mem",
        "s:arch:rx",
        "s:arch:tx"
      ],
      "kind": "grid",
      "min_width": 32
    },
    "history:edge": {
      "children": [
        "s:edge:cpu",
        "s:edge:mem",
        "s:edge:rx",
        "s:edge:tx"
      ],
      "kind": "grid",
      "min_width": 32
    },
    "host:arch": {
      "children": [
        "meters:arch",
        "history:arch",
        "cores:arch",
        "agents:arch",
        "procs:arch",
        "sandboxes:arch"
      ],
      "collapsed": true,
      "kind": "section",
      "subtitle": "16 cores · up 3 d 4 h · load 18.20",
      "title": "arch",
      "tone": "ask",
      "trailing": [
        "g:arch:cpu",
        "g:arch:mem",
        "g:arch:disk"
      ]
    },
    "host:edge": {
      "children": [
        "meters:edge",
        "history:edge",
        "cores:edge",
        "agents:edge",
        "procs:edge"
      ],
      "collapsed": true,
      "kind": "section",
      "subtitle": "4 cores · up 12 d 2 h · load 0.31",
      "title": "edge",
      "trailing": [
        "g:edge:cpu",
        "g:edge:mem",
        "g:edge:disk"
      ]
    },
    "host:mac": {
      "children": [
        "sandboxes:mac"
      ],
      "collapsed": true,
      "kind": "section",
      "subtitle": "Not supported on macOS yet",
      "title": "mac"
    },
    "host:studio": {
      "children": [],
      "kind": "section",
      "subtitle": "Unreachable since 14:02",
      "title": "studio",
      "tone": "muted"
    },
    "hosts": {
      "axis": "column",
      "children": [
        "host:arch",
        "host:edge",
        "host:mac",
        "host:studio"
      ],
      "kind": "stack"
    },
    "m:arch:cpu": {
      "caption": "load 18.20 17.31 9.87",
      "kind": "meter",
      "text": "91%",
      "title": "CPU",
      "tone": "ask",
      "value": 0.91
    },
    "m:arch:disk:0": {
      "caption": "of 928 GiB · containers",
      "kind": "meter",
      "text": "27.2 GiB free",
      "title": "/",
      "tone": "ask",
      "value": 0.971
    },
    "m:arch:disk:1": {
      "caption": "of 1.8 TiB",
      "kind": "meter",
      "text": "1.3 TiB free",
      "title": "/srv",
      "value": 0.302
    },
    "m:arch:mem": {
      "kind": "meter",
      "text": "56.1 / 61.0 GiB",
      "title": "Memory",
      "tone": "ask",
      "value": 0.919
    },
    "m:arch:swap": {
      "kind": "meter",
      "text": "1.9 / 16.0 GiB",
      "title": "Swap",
      "value": 0.119
    },
    "m:edge:cpu": {
      "caption": "load 0.31 0.28 0.25",
      "kind": "meter",
      "text": "8%",
      "title": "CPU",
      "value": 0.08
    },
    "m:edge:disk:0": {
      "caption": "of 117 GiB",
      "kind": "meter",
      "text": "88.0 GiB free",
      "title": "/",
      "value": 0.248
    },
    "m:edge:mem": {
      "kind": "meter",
      "text": "3.2 / 8.0 GiB",
      "title": "Memory",
      "value": 0.403
    },
    "m:edge:swap": {
      "kind": "meter",
      "text": "0 / 512 MiB",
      "title": "Swap",
      "value": 0.0
    },
    "sandboxes:arch": {
      "children": [
        "mt:arch"
      ],
      "kind": "section",
      "title": "Sandboxes"
    },
    "sandboxes:mac": {
      "children": [
        "mt:mac"
      ],
      "kind": "section",
      "title": "Sandboxes"
    },
    "meters:arch": {
      "children": [
        "m:arch:cpu",
        "m:arch:mem",
        "m:arch:swap",
        "m:arch:disk:0",
        "m:arch:disk:1"
      ],
      "kind": "grid",
      "min_width": 32
    },
    "meters:edge": {
      "children": [
        "m:edge:cpu",
        "m:edge:mem",
        "m:edge:swap",
        "m:edge:disk:0"
      ],
      "kind": "grid",
      "min_width": 32
    },
    "mt:arch": {
      "columns": [
        {
          "label": "Sandbox"
        },
        {
          "label": "State"
        },
        {
          "align": "end",
          "label": "CPU"
        },
        {
          "align": "end",
          "label": "Memory"
        },
        {
          "align": "end",
          "label": "Disk",
          "narrow": false
        }
      ],
      "kind": "table",
      "rows": [
        {
          "cells": [
            "groceries",
            "Running",
            "38%",
            "1.2 / 4.0 GiB",
            "3.0 GiB"
          ]
        },
        {
          "cells": [
            "billing",
            "Running",
            "4%",
            "0.6 / 4.0 GiB",
            "—"
          ]
        },
        {
          "cells": [
            "website",
            "Stopped",
            "—",
            "—",
            "1.8 GiB"
          ],
          "tone": "muted"
        }
      ]
    },
    "mt:mac": {
      "columns": [
        {
          "label": "Sandbox"
        },
        {
          "label": "State"
        },
        {
          "align": "end",
          "label": "CPU"
        },
        {
          "align": "end",
          "label": "Memory"
        },
        {
          "align": "end",
          "label": "Disk",
          "narrow": false
        }
      ],
      "kind": "table",
      "rows": [
        {
          "cells": [
            "ios-build",
            "Running",
            "60%",
            "6.1 / 8.0 GiB",
            "13.9 GiB"
          ]
        }
      ]
    },
    "notices": {
      "children": [
        "warn:arch:disk",
        "warn:arch:memory",
        "warn:arch:load"
      ],
      "kind": "list",
      "style": "notices"
    },
    "procs:arch": {
      "columns": [
        {
          "label": "Process"
        },
        {
          "align": "end",
          "label": "CPU"
        },
        {
          "align": "end",
          "label": "Memory"
        }
      ],
      "empty": "Measuring…",
      "kind": "table",
      "rows": [
        {
          "cells": [
            "rustc",
            "26%",
            "5.0 GiB"
          ]
        },
        {
          "cells": [
            "isim-runtime",
            "11%",
            "6.0 GiB"
          ]
        },
        {
          "cells": [
            "brave",
            "2%",
            "2.1 GiB"
          ]
        },
        {
          "cells": [
            "claude",
            "1%",
            "640 MiB"
          ]
        },
        {
          "cells": [
            "vendetta",
            "0%",
            "88.0 MiB"
          ]
        }
      ],
      "title": "Processes"
    },
    "procs:edge": {
      "columns": [
        {
          "label": "Process"
        },
        {
          "align": "end",
          "label": "CPU"
        },
        {
          "align": "end",
          "label": "Memory"
        }
      ],
      "empty": "Measuring…",
      "kind": "table",
      "rows": [
        {
          "cells": [
            "vendetta",
            "3%",
            "120 MiB"
          ]
        },
        {
          "cells": [
            "tailscaled",
            "1%",
            "48.0 MiB"
          ]
        }
      ],
      "title": "Processes"
    },
    "s:arch:cpu": {
      "caption": "15 min",
      "kind": "sparkline",
      "max": 100.0,
      "points": [
        70.0,
        72.8,
        75.6,
        78.3,
        80.8,
        83.1,
        85.1,
        86.8,
        88.2,
        89.2,
        null,
        null,
        89.8,
        89.2,
        88.2,
        86.8,
        85.1,
        83.1,
        80.8,
        78.3,
        75.6,
        72.8,
        70.0,
        67.1,
        64.3,
        61.7,
        59.2,
        56.9,
        54.9,
        53.2,
        51.8,
        50.8,
        50.2,
        50.0,
        50.2,
        50.8,
        51.8,
        53.2,
        54.9,
        56.9,
        59.2,
        61.7,
        64.4,
        67.2,
        70.1,
        72.9,
        75.7,
        78.4,
        80.9,
        83.1,
        85.2,
        86.9,
        88.2,
        89.2,
        89.8,
        90.0,
        89.8,
        89.2,
        88.2,
        86.8,
        85.1,
        83.0,
        80.8,
        78.2,
        75.6,
        72.8,
        69.9,
        67.1,
        64.3,
        61.6,
        59.1,
        56.8,
        54.8,
        53.1,
        51.8,
        50.8,
        50.2,
        50.0,
        50.2,
        50.8,
        51.8,
        53.2,
        54.9,
        57.0,
        59.3,
        61.8,
        64.5,
        67.3,
        70.1,
        72.9
      ],
      "text": "91%",
      "title": "CPU",
      "tone": "ask"
    },
    "s:arch:mem": {
      "caption": "15 min",
      "kind": "sparkline",
      "max": 100.0,
      "points": [
        88.0,
        88.6,
        89.1,
        89.7,
        90.2,
        90.6,
        91.0,
        91.4,
        91.6,
        91.8,
        null,
        null,
        92.0,
        91.8,
        91.6,
        91.4,
        91.0,
        90.6,
        90.2,
        89.7,
        89.1,
        88.6,
        88.0,
        87.4,
        86.9,
        86.3,
        85.8,
        85.4,
        85.0,
        84.6,
        84.4,
        84.2,
        84.0,
        84.0,
        84.0,
        84.2,
        84.4,
        84.6,
        85.0,
        85.4,
        85.8,
        86.3,
        86.9,
        87.4,
        88.0,
        88.6,
        89.1,
        89.7,
        90.2,
        90.6,
        91.0,
        91.4,
        91.6,
        91.8,
        92.0,
        92.0,
        92.0,
        91.8,
        91.6,
        91.4,
        91.0,
        90.6,
        90.2,
        89.6,
        89.1,
        88.6,
        88.0,
        87.4,
        86.9,
        86.3,
        85.8,
        85.4,
        85.0,
        84.6,
        84.4,
        84.2,
        84.0,
        84.0,
        84.0,
        84.2,
        84.4,
        84.6,
        85.0,
        85.4,
        85.9,
        86.4,
        86.9,
        87.5,
        88.0,
        88.6
      ],
      "text": "92%",
      "title": "Memory",
      "tone": "ask"
    },
    "s:arch:rx": {
      "caption": "15 min",
      "kind": "sparkline",
      "points": [
        2000000.0,
        2213558.0,
        2422764.0,
        2623358.0,
        2811251.0,
        2982617.0,
        3133963.0,
        3262206.0,
        3364734.0,
        3439458.0,
        null,
        null,
        3484585.0,
        3438923.0,
        3363946.0,
        3261181.0,
        3132721.0,
        2981183.0,
        2809655.0,
        2621632.0,
        2420944.0,
        2211680.0,
        1998103.0,
        1784565.0,
        1575416.0,
        1374918.0,
        1187154.0,
        1015951.0,
        864796.0,
        736770.0,
        634480.0,
        560010.0,
        514878.0,
        500003.0,
        515688.0,
        561614.0,
        636844.0,
        739847.0,
        868524.0,
        1020252.0,
        1191942.0,
        1380095.0,
        1580877.0,
        1790198.0,
        2003793.0,
        2217312.0,
        2426403.0,
        2626806.0,
        2814440.0,
        2985480.0,
        3136443.0,
        3264252.0,
        3366304.0,
        3440520.0,
        3485388.0,
        3499993.0,
        3484037.0,
        3437847.0,
        3362363.0,
        3259123.0,
        3130230.0,
        2978310.0,
        2806459.0,
        2618178.0,
        2417302.0,
        2207924.0,
        1994310.0,
        1780812.0,
        1571779.0,
        1371471.0,
        1183968.0,
        1013091.0,
        862320.0,
        734728.0,
        632914.0,
        558952.0,
        514350.0,
        500015.0,
        516240.0,
        562694.0,
        638432.0,
        741909.0,
        871018.0,
        1023128.0,
        1195141.0,
        1383551.0,
        1584520.0,
        1793955.0,
        2007587.0,
        2221064.0
      ],
      "text": "1.2 MB/s",
      "title": "Download"
    },
    "s:arch:tx": {
      "caption": "15 min",
      "kind": "sparkline",
      "points": [
        300000.0,
        328474.0,
        356369.0,
        383114.0,
        408167.0,
        431016.0,
        451195.0,
        468294.0,
        481965.0,
        491928.0,
        null,
        null,
        497945.0,
        491856.0,
        481859.0,
        468157.0,
        451029.0,
        430824.0,
        407954.0,
        382884.0,
        356126.0,
        328224.0,
        299747.0,
        271275.0,
        243389.0,
        216656.0,
        191621.0,
        168793.0,
        148640.0,
        131569.0,
        117931.0,
        108001.0,
        101984.0,
        100000.0,
        102092.0,
        108215.0,
        118246.0,
        131980.0,
        149137.0,
        169367.0,
        192259.0,
        217346.0,
        244117.0,
        272026.0,
        300506.0,
        328975.0,
        356854.0,
        383574.0,
        408592.0,
        431397.0,
        451526.0,
        468567.0,
        482174.0,
        492069.0,
        498052.0,
        499999.0,
        497872.0,
        491713.0,
        481648.0,
        467883.0,
        450697.0,
        430441.0,
        407528.0,
        382424.0,
        355640.0,
        327723.0,
        299241.0,
        270775.0,
        242904.0,
        216196.0,
        191196.0,
        168412.0,
        148309.0,
        131297.0,
        117722.0,
        107860.0,
        101913.0,
        100002.0,
        102165.0,
        108359.0,
        118458.0,
        132255.0,
        149469.0,
        169750.0,
        192685.0,
        217807.0,
        244603.0,
        272527.0,
        301012.0,
        329475.0
      ],
      "text": "340 KB/s",
      "title": "Upload"
    },
    "s:edge:cpu": {
      "caption": "15 min",
      "kind": "sparkline",
      "max": 100.0,
      "points": [
        8.0,
        8.6,
        9.1,
        9.7,
        10.2,
        10.6,
        11.0,
        11.4,
        11.6,
        11.8,
        12.0,
        12.0,
        12.0,
        11.8,
        11.6,
        11.4,
        11.0,
        10.6,
        10.2,
        9.7,
        9.1,
        8.6,
        8.0,
        7.4,
        6.9,
        6.3,
        5.8,
        5.4,
        5.0,
        4.6,
        4.4,
        4.2,
        4.0,
        4.0,
        4.0,
        4.2,
        4.4,
        4.6,
        5.0,
        5.4,
        5.8,
        6.3,
        6.9,
        7.4,
        8.0,
        8.6,
        9.1,
        9.7,
        10.2,
        10.6,
        11.0,
        11.4,
        11.6,
        11.8,
        12.0,
        12.0,
        12.0,
        11.8,
        11.6,
        11.4,
        11.0,
        10.6,
        10.2,
        9.6,
        9.1,
        8.6,
        8.0,
        7.4,
        6.9,
        6.3,
        5.8,
        5.4,
        5.0,
        4.6,
        4.4,
        4.2,
        4.0,
        4.0,
        4.0,
        4.2,
        4.4,
        4.6,
        5.0,
        5.4,
        5.9,
        6.4,
        6.9,
        7.5,
        8.0,
        8.6
      ],
      "text": "8%",
      "title": "CPU"
    },
    "s:edge:mem": {
      "caption": "15 min",
      "kind": "sparkline",
      "max": 100.0,
      "points": [
        42.0,
        42.1,
        42.3,
        42.4,
        42.5,
        42.7,
        42.8,
        42.8,
        42.9,
        43.0,
        43.0,
        43.0,
        43.0,
        43.0,
        42.9,
        42.8,
        42.8,
        42.7,
        42.5,
        42.4,
        42.3,
        42.1,
        42.0,
        41.9,
        41.7,
        41.6,
        41.5,
        41.3,
        41.2,
        41.2,
        41.1,
        41.0,
        41.0,
        41.0,
        41.0,
        41.0,
        41.1,
        41.2,
        41.2,
        41.3,
        41.5,
        41.6,
        41.7,
        41.9,
        42.0,
        42.1,
        42.3,
        42.4,
        42.5,
        42.7,
        42.8,
        42.8,
        42.9,
        43.0,
        43.0,
        43.0,
        43.0,
        43.0,
        42.9,
        42.8,
        42.8,
        42.7,
        42.5,
        42.4,
        42.3,
        42.1,
        42.0,
        41.9,
        41.7,
        41.6,
        41.5,
        41.3,
        41.2,
        41.2,
        41.1,
        41.0,
        41.0,
        41.0,
        41.0,
        41.0,
        41.1,
        41.2,
        41.2,
        41.3,
        41.5,
        41.6,
        41.7,
        41.9,
        42.0,
        42.1
      ],
      "text": "40%",
      "title": "Memory"
    },
    "s:edge:rx": {
      "caption": "15 min",
      "kind": "sparkline",
      "points": [
        100000.0,
        107119.0,
        114092.0,
        120779.0,
        127042.0,
        132754.0,
        137799.0,
        142074.0,
        145491.0,
        147982.0,
        149495.0,
        150000.0,
        149486.0,
        147964.0,
        145465.0,
        142039.0,
        137757.0,
        132706.0,
        126989.0,
        120721.0,
        114031.0,
        107056.0,
        99937.0,
        92819.0,
        85847.0,
        79164.0,
        72905.0,
        67198.0,
        62160.0,
        57892.0,
        54483.0,
        52000.0,
        50496.0,
        50000.0,
        50523.0,
        52054.0,
        54561.0,
        57995.0,
        62284.0,
        67342.0,
        73065.0,
        79336.0,
        86029.0,
        93007.0,
        100126.0,
        107244.0,
        114213.0,
        120894.0,
        127148.0,
        132849.0,
        137881.0,
        142142.0,
        145543.0,
        148017.0,
        149513.0,
        150000.0,
        149468.0,
        147928.0,
        145412.0,
        141971.0,
        137674.0,
        132610.0,
        126882.0,
        120606.0,
        113910.0,
        106931.0,
        99810.0,
        92694.0,
        85726.0,
        79049.0,
        72799.0,
        67103.0,
        62077.0,
        57824.0,
        54430.0,
        51965.0,
        50478.0,
        50000.0,
        50541.0,
        52090.0,
        54614.0,
        58064.0,
        62367.0,
        67438.0,
        73171.0,
        79452.0,
        86151.0,
        93132.0,
        100253.0,
        107369.0
      ],
      "text": "88 KB/s",
      "title": "Download"
    },
    "s:edge:tx": {
      "caption": "15 min",
      "kind": "sparkline",
      "points": [
        50000.0,
        54271.0,
        58455.0,
        62467.0,
        66225.0,
        69652.0,
        72679.0,
        75244.0,
        77295.0,
        78789.0,
        79697.0,
        80000.0,
        79692.0,
        78778.0,
        77279.0,
        75224.0,
        72654.0,
        69624.0,
        66193.0,
        62433.0,
        58419.0,
        54234.0,
        49962.0,
        45691.0,
        41508.0,
        37498.0,
        33743.0,
        30319.0,
        27296.0,
        24735.0,
        22690.0,
        21200.0,
        20298.0,
        20000.0,
        20314.0,
        21232.0,
        22737.0,
        24797.0,
        27370.0,
        30405.0,
        33839.0,
        37602.0,
        41618.0,
        45804.0,
        50076.0,
        54346.0,
        58528.0,
        62536.0,
        66289.0,
        69710.0,
        72729.0,
        75285.0,
        77326.0,
        78810.0,
        79708.0,
        80000.0,
        79681.0,
        78757.0,
        77247.0,
        75182.0,
        72605.0,
        69566.0,
        66129.0,
        62364.0,
        58346.0,
        54158.0,
        49886.0,
        45616.0,
        41436.0,
        37429.0,
        33679.0,
        30262.0,
        27246.0,
        24695.0,
        22658.0,
        21179.0,
        20287.0,
        20000.0,
        20325.0,
        21254.0,
        22769.0,
        24838.0,
        27420.0,
        30463.0,
        33903.0,
        37671.0,
        41690.0,
        45879.0,
        50152.0,
        54421.0
      ],
      "text": "21 KB/s",
      "title": "Upload"
    },
    "top": {
      "axis": "column",
      "children": [
        "head",
        "notices",
        "hosts"
      ],
      "kind": "stack"
    },
    "warn:arch:disk": {
      "kicker": "arch",
      "kind": "notice",
      "text": "27.2 GiB free on /",
      "tone": "ask"
    },
    "warn:arch:load": {
      "kicker": "arch",
      "kind": "notice",
      "text": "Load 17.3 on 16 cores",
      "tone": "ask"
    },
    "warn:arch:memory": {
      "kicker": "arch",
      "kind": "notice",
      "text": "Memory 92% used",
      "tone": "ask"
    }
  },
  "page": "resources",
  "root": "top",
  "title": "Resources"
}
"""#

    /// tests/fixtures/resources-page-measuring.json
    static let measuring = #"""
{
  "nodes": {
    "head": {
      "kind": "header",
      "subtitle": "1 host",
      "title": "Resources"
    },
    "host:arch": {
      "children": [],
      "kind": "section",
      "subtitle": "Measuring…",
      "title": "arch"
    },
    "hosts": {
      "axis": "column",
      "children": [
        "host:arch"
      ],
      "kind": "stack"
    },
    "notices": {
      "children": [],
      "kind": "list",
      "style": "notices"
    },
    "top": {
      "axis": "column",
      "children": [
        "head",
        "notices",
        "hosts"
      ],
      "kind": "stack"
    }
  },
  "page": "resources",
  "root": "top",
  "title": "Resources"
}
"""#

    /// tests/fixtures/resources-nav.json
    static let nav = #"""
{
  "icon": {
    "symbol": "chart"
  },
  "id": "resources",
  "key": "f",
  "label": "Resources",
  "on": {
    "page": "resources"
  },
  "order": 40,
  "slot": "nav",
  "status": {
    "text": "88%",
    "tone": "ask"
  }
}
"""#
}

#endif
