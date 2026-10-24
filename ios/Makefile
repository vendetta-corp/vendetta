.PHONY: project mobile-build-ipa

project:
	scripts/generate-project.sh

# Unsigned IPA for on-device signing: make mobile-build-ipa IPA_OUTPUT=/abs/path.ipa
mobile-build-ipa:
	scripts/build-ipa.sh "$(IPA_OUTPUT)" $(BUILD_NUMBER)
