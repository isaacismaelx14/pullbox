# Changelog

## [0.4.0](https://github.com/isaacismaelx14/pullbox/compare/pullbox-v0.3.1...pullbox-v0.4.0) (2026-12-22)


### Features

* **convert:** change a video's container from Rust ([d667b52](https://github.com/isaacismaelx14/pullbox/commit/d667b524149a933cb11ba7da67a38983c7d82283))
* **music:** keep lyrics on disk once found ([886dd21](https://github.com/isaacismaelx14/pullbox/commit/886dd21c7b3578c9150c991c4c3a8a40760a9070))
* **player:** go anywhere in a film while it is being converted ([7e988ca](https://github.com/isaacismaelx14/pullbox/commit/7e988cabf82909a38ff200af88f9419c64be70eb))
* **ui:** add the Convert tool ([b597dce](https://github.com/isaacismaelx14/pullbox/commit/b597dce4dbf4c98924f830d027e8238d8afce5c7))


### Fixes

* **compress:** keep compressed files beside the download folder ([c3b4d58](https://github.com/isaacismaelx14/pullbox/commit/c3b4d5808e66260c20d36e3187bf7e02a97d0f88))
* **playback:** refuse a suffix range asked of an empty file ([972e758](https://github.com/isaacismaelx14/pullbox/commit/972e7588255855a412bc8d562637349b7337b527))
* **player:** show a film's length and start it from the beginning ([7209091](https://github.com/isaacismaelx14/pullbox/commit/7209091e8fbdb89c67c4968ca47be249db9cd3f1))
* **video-encoder:** make the chosen encoder forgettable ([7d3e079](https://github.com/isaacismaelx14/pullbox/commit/7d3e07910f058dbd164d96519df104e9e254abc5))


### Refactoring

* **compress:** port the compressor to Rust ([be5b924](https://github.com/isaacismaelx14/pullbox/commit/be5b9242e8e40f6dc6e21f9e451f244acaa8c63c))
* **gallery, video-encoder:** port the two spawning modules to Rust ([0633a62](https://github.com/isaacismaelx14/pullbox/commit/0633a629d5c5f9f1c3209a933c709edadd2c176e))
* **hls:** port the encoder sessions to Rust ([0027cea](https://github.com/isaacismaelx14/pullbox/commit/0027cea0bc609f7fdf862183f4b3e5b8def67596))
* **jobs:** port the job registry to Rust ([4106310](https://github.com/isaacismaelx14/pullbox/commit/41063109dbe67fe772a41cff88afe2fac6653d6d))
* **lookup:** port the three network modules to Rust ([e9b6249](https://github.com/isaacismaelx14/pullbox/commit/e9b624955b6a1ec93cebebc7123c5f36f2308357))
* **music:** port the tag editor to Rust ([c97a83d](https://github.com/isaacismaelx14/pullbox/commit/c97a83d37bfa48c5278af7921207c70140ee6e85))
* **organize:** port the organizer to Rust ([900ddbd](https://github.com/isaacismaelx14/pullbox/commit/900ddbd240ea0543f64d94822fbd52657db76af2))
* **playback:** finish the port with the re-encoding path ([870d262](https://github.com/isaacismaelx14/pullbox/commit/870d262ca8a284481031419a9622ef60b4027f55))
* **playback:** port the deciding and the direct path to Rust ([62ce729](https://github.com/isaacismaelx14/pullbox/commit/62ce72913583b87c57925767df1a6c92dc32f549))
* **probe-cache:** port the probe cache to Rust ([3d0a0d0](https://github.com/isaacismaelx14/pullbox/commit/3d0a0d014edab21322cc60cdc9b8277a3c5e7f59))
* replace the Next.js backend with Rust and add Convert ([fc599c2](https://github.com/isaacismaelx14/pullbox/commit/fc599c28319aa6ea1b79cf9e458ed9f26e393feb))
* **server:** serve every route from Rust ([210cec9](https://github.com/isaacismaelx14/pullbox/commit/210cec98c11c3530ae15de0a16f02d58b3ed4c50))
* **tool-install:** port the installer to Rust ([a8da9b2](https://github.com/isaacismaelx14/pullbox/commit/a8da9b23531e41189f35a5ed175b414545e3ae6c))
* **torrent-files:** port the folder reader to Rust ([2bf79f9](https://github.com/isaacismaelx14/pullbox/commit/2bf79f9406d24c1645a54a7195139e4ff18bdbba))
* **ui:** build the interface with Vite and drop Next.js ([eae11fa](https://github.com/isaacismaelx14/pullbox/commit/eae11fa710fbcb4878fde6c7c67831211923197d))


### Documentation

* describe the app without a Node server ([e720d33](https://github.com/isaacismaelx14/pullbox/commit/e720d332e4439eb102c97864be8f99c5e2569605))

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
