#!/bin/sh
# Builds window/target/release/Steward.app.
#
# The app is signed without a certificate and isn't notarized, so on another Mac,
# Gatekeeper blocks a downloaded copy until the user allows it in System Settings.
# TODO(alvin): sign and notarize it with an Apple Developer account before giving it to
# anyone else.
set -eu
cd "$(dirname "$0")/.."

cargo build --release --locked
# `cargo pkgid` ends in `#steward-window@0.1.0`, or in `#0.1.0` if the directory has the
# crate's name.
version=$(cargo pkgid | sed 's/.*[#@]//')

app=target/release/Steward.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/steward-window "$app/Contents/MacOS/Steward"
cp bundle/Steward.icns "$app/Contents/Resources/"
# Geist's licence has to go wherever the font does.
cp fonts/OFL.txt "$app/Contents/Resources/Geist-OFL.txt"
cp bundle/Info.plist "$app/Contents/"
plutil -insert CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -insert CFBundleVersion -string "$version" "$app/Contents/Info.plist"
codesign --force --sign - "$app"

echo "Built window/$app"
