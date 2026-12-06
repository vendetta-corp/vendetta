# iOS builds and CI

Building the iOS app, signing it in CI, and the app protocol's shape for clients. The user page is `docs/apps.md`; checks are in `apps-ios-checks.md`.

## Build

The app lives in `ios/`: a SwiftUI app and `VendettaKit`, its protocol state. There is
no App Store build yet. Build an unsigned IPA on a Mac, and sign it on the device (for
example with Feather) or with your own account:

```sh
cd ios
make project                                   # regenerate the Xcode project (XcodeGen)
make mobile-build-ipa IPA_OUTPUT=$PWD/Vendetta.ipa
```

### Signed builds from CI

Every `ios` workflow run (`.forgejo/workflows/ios.yml`, on the Mac runner) builds the
unsigned IPA, signs it with each signing identity (`ios/scripts/ci-sign.sh`, using
`sign-ipa.sh` and a pinned `rcodesign`), and publishes each as an install page on R2
(`ios/scripts/publish-ota.py`):

```
https://<R2 public host>/<prefix>/<version>/<build>/<sha256>.html
```

Each identity signs with its own profile's bundle ID, team, push environment, and optional
`display_name`, so each gets its own link: prefix `adhoc/dev.gngeorgiev.vendetta.dev` is the
owner's "Vendetta Dev", a separate app beside the TestFlight one. The links are in the run's `summary.txt` on
the `ci-logs` branch (`install NAME: URL`). The
version is `VERSION` plus the build, and the build is the run number plus 34.
Signing runs whenever an IPA was built, even if a test failed.
A test host that died mid-run (xcodebuild's "Restarting after unexpected exit, crash, or test
timeout") leaves its crash report in `crashes/` on `ci-logs`, its crashed thread in the step log.

Repository secrets:

| Secret | Holds |
| --- | --- |
| `IOS_SIGNING_<NAME>` | One identity: JSON with `p12` and `profile` (base64), `password`, `prefix` (its R2 folder), and optional `share_profile` (base64) and `display_name` |
| `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` | S3 key pair of a Cloudflare token with R2 object read and write on the IPA bucket only |
| `IOS_APPSTORE_SIGNING` | The App Store identity: JSON with `p12`, `profile`, and `share_profile` (base64) and `password` |
| `ASC_API_KEY` | App Store Connect API key: JSON with `key_id`, `issuer_id`, and `p8` |

With both App Store secrets set, every run also signs the build with the App Store profile
and uploads it to TestFlight (`ios/scripts/testflight-upload.py`, App Store Connect's build
upload API); `summary.txt` says `testflight: uploaded` or `FAILED`. Runs with `test_prefix`
skip it. Store them with `set-signing-secret.py appstore DIR` and `asc-key DIR`.
The App Store Connect app is "Vendetta Terminal" (the store name "Vendetta" is taken); the
home screen shows "Vendetta".

The share extension (`VendettaShare.appex`) is signed with `share_profile`, a profile for
the app's bundle ID plus `.share`; an identity without one installs without the extension.
Both profiles need the App Group `group.` plus the app's bundle ID
(`group.dev.gngeorgiev.vendetta`, `group.dev.gngeorgiev.vendetta.dev`), through which the
extension hands shares to the app. App Groups are created and assigned to App IDs in the
developer portal; App Store Connect's API cannot. Changing an App ID's capabilities
invalidates its profiles: make new ones and store the identities again.

To add an identity, put its `adhoc.p12`, `adhoc.password`, `adhoc.mobileprovision`, and
optionally `share.mobileprovision` and `display_name` in a folder and store it under its own
prefix, with a Forgejo token on stdin:

```sh
ios/scripts/set-signing-secret.py adhoc /path/to/folder adhoc/dev.gngeorgiev.vendetta.dev < forgejo-token
```

The next run signs with it too. Run the workflow by hand with `test_prefix` (for
example `ci-test`) to publish under that folder instead.

The Mac keeps the run's checkout and its builds in `~/Library/Caches/vendetta-ci/ios`, so a
run builds only what changed; past 30 GB they start over. Run the workflow by hand with
`clean` to build from scratch.

## One protocol

[app-protocol.md](app-protocol.md) describes the protocol. The server
does the work clients would otherwise repeat: it cleans titles, turns question
menus and Progress into data, with what changed between lists, splits a running turn into responses, marks
buttons, extracts links and the prose to read aloud, sorts history, checks
schedule times, expands @-mentions, and tells clients which transcript history
repeats a live message. The clients only render.

The message types are Rust structs in `crates/app-wire/src/lib.rs`;
typeshare generates `web/src/kit/wire.ts` and the iOS kit's `Wire.swift` from
them. `fixtures/app/` holds frame sequences the server builds, with the state a
client must reach; both clients' tests replay them.
