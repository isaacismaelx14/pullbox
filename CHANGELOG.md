# Changelog

## [0.3.1](https://github.com/isaacismaelx14/pullbox/compare/pullbox-v0.3.0...pullbox-v0.3.1) (2026-12-12)


### Documentation

* report conduct issues through GitHub instead of a personal inbox ([f6f0d47](https://github.com/isaacismaelx14/pullbox/commit/f6f0d4743a8ff39bf48cfdd5baf9793426991b1a))

## [0.3.0](https://github.com/isaacismaelx14/pullbox/compare/pullbox-v0.2.2...pullbox-v0.3.0) (2026-12-11)


### Features

* **desktop:** update Pullbox from inside Pullbox ([8f81749](https://github.com/isaacismaelx14/pullbox/commit/8f81749e1b806ce365f3f3ab2f01e5acd378b822))

## [0.2.2](https://github.com/isaacismaelx14/pullbox/compare/pullbox-v0.2.1...pullbox-v0.2.2) (2026-12-11)


### Fixes

* **desktop:** keep Windows from opening a console next to the app ([e41285c](https://github.com/isaacismaelx14/pullbox/commit/e41285c102565249cefbc93bf3efbbda6819411b))


### Documentation

* say what macOS actually does on first open ([c50158d](https://github.com/isaacismaelx14/pullbox/commit/c50158d9889ce5ee23c7f69e7773727761d4cb06))

## [0.2.1](https://github.com/isaacismaelx14/pullbox/compare/pullbox-v0.2.0...pullbox-v0.2.1) (2026-12-11)


### Fixes

* **ci:** stop release-please from breaking the format check ([c1935f2](https://github.com/isaacismaelx14/pullbox/commit/c1935f225311b7ec7ccadcb9ed1df982a918f765))
* **desktop:** ship a server the app can actually start ([3171be8](https://github.com/isaacismaelx14/pullbox/commit/3171be8b266479d15eef466d08b419f86ecd2d96))
* **downloads:** queue a playlist instead of hiding it behind one card ([bd4c2db](https://github.com/isaacismaelx14/pullbox/commit/bd4c2db32307fff1ed37514411bbe61be9d3a325))


### Documentation

* give the code of conduct a contact to report to ([b7a79cb](https://github.com/isaacismaelx14/pullbox/commit/b7a79cb04003d7f03bba9a6c004045c42f116b7f))

## [0.2.0](https://github.com/isaacismaelx14/pullbox/compare/pullbox-v0.1.0...pullbox-v0.2.0) (2026-12-10)


### Features

* **app:** ask what the app is for, and shape the nav around it ([f35bafe](https://github.com/isaacismaelx14/pullbox/commit/f35bafe2caae0e9c39021b75d7c48a4ea322c598))
* build Pullbox, a local media download and compression app ([d9e74a7](https://github.com/isaacismaelx14/pullbox/commit/d9e74a74f61a6fd2e0e38fbcd91d99d9ed9941be))
* **desktop:** build for macOS, Windows and Linux ([c8fee31](https://github.com/isaacismaelx14/pullbox/commit/c8fee31faa6dfd50fea7713ec6a6f3536371d4cd))
* **downloads:** find the other youtube version of a recording ([b12e02a](https://github.com/isaacismaelx14/pullbox/commit/b12e02a2dbd991862675371848af1fd841fdadd2))
* **downloads:** one queue for links, magnets and torrents ([6d674fb](https://github.com/isaacismaelx14/pullbox/commit/6d674fbf84459b44a5c360e9b6fd37f3e8e96446))
* **music:** let the lyrics be read freely while the song plays ([4057a8a](https://github.com/isaacismaelx14/pullbox/commit/4057a8a43c91b4c8929714e1cec7b5c1a28353bc))
* **music:** look up track metadata through Deezer with an on-disk memo ([257dfde](https://github.com/isaacismaelx14/pullbox/commit/257dfdeae3789728b1cce3dc31e1e822a8650acf))
* **tools:** fetch yt-dlp and ffmpeg instead of asking people to install them ([445ae63](https://github.com/isaacismaelx14/pullbox/commit/445ae6384ab5db20e34d31fb89ac161728d9874b))
* **torrents:** list, play and reveal the files a torrent produced ([aa68249](https://github.com/isaacismaelx14/pullbox/commit/aa68249fe8938e041bd512101b7aafd304de6197))


### Fixes

* **ci:** build the intel macos release on a runner that still exists ([bd30d73](https://github.com/isaacismaelx14/pullbox/commit/bd30d73871333e6bde4e13e8216d8f9ff0e6a1b6))
* **ci:** make the checks pass on a checkout that has nothing built yet ([a2ca3bd](https://github.com/isaacismaelx14/pullbox/commit/a2ca3bd407494eef9264218ad2d6205c3f9c1d34))
* **compress:** choose an encoder the machine can actually run ([a1c5a0b](https://github.com/isaacismaelx14/pullbox/commit/a1c5a0b7d01956149149d416bafac451dfdcad37))
* **desktop:** let the stager find pnpm on windows ([5d71088](https://github.com/isaacismaelx14/pullbox/commit/5d71088378c845b0bc7698da52c80752769cb61a))
* **desktop:** show a window before the server answers ([4329f16](https://github.com/isaacismaelx14/pullbox/commit/4329f16fbebfd7c2cd364bf9fb01e1ba6c9a90ec))
* **release:** keep Cargo.lock in step with the version bump ([a99885f](https://github.com/isaacismaelx14/pullbox/commit/a99885ff92dcb4de1543c9453d9e0fb0691242e5))


### Performance

* **downloads:** stop asking youtube what it already answered ([4586740](https://github.com/isaacismaelx14/pullbox/commit/45867402d376179ef1c0bfae988a6a97c64e1c48))


### Documentation

* say where the tools actually come from ([efc6339](https://github.com/isaacismaelx14/pullbox/commit/efc6339cc0264916a19e5204d840db72719b01da))
* write the project up for people who did not build it ([b62f65e](https://github.com/isaacismaelx14/pullbox/commit/b62f65e9b3be9dfa2863f4d166702d2b2b2ab8d1))


### Build

* **release:** cut releases from the commit messages ([2012a85](https://github.com/isaacismaelx14/pullbox/commit/2012a858882cda944178b7dc83217040927b43f4))
