.PHONY: project mobile-build-ipa sign-ipa

project:
	scripts/generate-project.sh

# Unsigned IPA for on-device signing: make mobile-build-ipa IPA_OUTPUT=/abs/path.ipa
mobile-build-ipa:
	scripts/build-ipa.sh "$(IPA_OUTPUT)" $(BUILD_NUMBER)

# Ad-hoc signed IPA for direct install: make sign-ipa IPA_INPUT=unsigned.ipa IPA_OUTPUT=signed.ipa
sign-ipa:
	scripts/sign-ipa.sh "$(IPA_INPUT)" "$(IPA_OUTPUT)"
