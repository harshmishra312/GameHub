# GameHub

A light games hub for Windows 10 and 11: library, play time, save backups, Extract & Merge, and an uninstaller that asks before every deletion.

## Install
1. Download `GameHub.zip` from [the latest release](https://github.com/harshmishra312/GameHub/releases/latest).
2. Unpack it into a normal folder, such as `C:\GameHub` (not Program Files).
3. Open `GameHub.exe`. If Windows says it doesn't know the program, choose **More info**, then **Run anyway**.
4. In **Settings**, add the folders where your games and downloads are.

GameHub looks for a new version on GitHub each time it opens and installs it by itself. Settings, history, registry backups and logs stay on your PC, in the `data` folder next to the program.

## Build
`cargo build --release`, then `tools\package.ps1`. To publish: raise the version in `Cargo.toml`, edit `CHANGES.md`, and push a tag such as `v0.3.0`.

## Third-party parts
- Sounds made with elevenlabs.io, https://elevenlabs.io
- The picture search under Customize asks https://www.steamgriddb.com with your own key. The pictures belong to the people who made them
- 7-Zip (`bin\7z.exe`, `bin\7z.dll`), licence in `bin\7-Zip-License.txt`, https://www.7-zip.org
- Save locations: Ludusavi Manifest (MIT), https://github.com/mtkennerly/ludusavi-manifest, built from PCGamingWiki data
- Leftover locations were checked against Bulk Crap Uninstaller (Apache 2.0), https://github.com/Klocman/Bulk-Crap-Uninstaller
- Rust libraries: see `THIRD-PARTY.txt`
