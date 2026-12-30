# iOS builds and CI

User page: `docs/apps.md`; checks: [apps-ios-checks.md](apps-ios-checks.md).

## Build

Unsigned IPA on a Mac (sign on device or with your own account):

```sh
cd ios
make project                                   # regenerate the Xcode project (XcodeGen)
make mobile-build-ipa IPA_OUTPUT=$PWD/Vendetta.ipa
```

### TestFlight

By `scripts/deploy/iphone.py` ([deploy.md](deploy.md)), or `round.sh` when `ios/` changed ([the user's guide](../deploy.md)). Both sign with `ios/scripts/sign-ipa.sh` and upload with `ios/scripts/testflight-upload.py`; their headers name the files and keys.

Version is `VERSION`; Apple refuses a build number twice. The store app is "Vendetta Terminal"; the home screen shows "Vendetta".

### Signing

- Each identity is a separate app (`dev.gngeorgiev.vendetta.dev` is "Vendetta Dev").
- Profiles need the App Group `group.` + bundle ID. App Groups can only be created and assigned in the developer portal, not the API. Changing an App ID's capabilities invalidates its profiles: make new ones.
