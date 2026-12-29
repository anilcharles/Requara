# Changelog

## [1.5.1](https://github.com/anilcharles/Requara/compare/server-v1.5.0...server-v1.5.1) (2026-12-29)


### Bug Fixes

* **desktop:** check an Ask Requara key with Anthropic instead of always refusing it ([#1250](https://github.com/anilcharles/Requara/issues/1250)) ([1774a1a](https://github.com/anilcharles/Requara/commit/1774a1a24ae77d8b56f71b996bbaf1d83bf27fa2))

## [1.5.0](https://github.com/anilcharles/Requara/compare/server-v1.4.0...server-v1.5.0) (2026-12-26)


### Features

* **web,desktop,cli:** set up Codex as well as Claude Code over MCP ([#1235](https://github.com/anilcharles/Requara/issues/1235)) ([8ad8351](https://github.com/anilcharles/Requara/commit/8ad8351613bd7074f6e63f6d73874fe06e9ff9b5))

## [1.4.0](https://github.com/anilcharles/Requara/compare/server-v1.3.0...server-v1.4.0) (2026-12-25)


### Features

* **server:** keep large response bodies in Azure Blob Storage ([#1218](https://github.com/anilcharles/Requara/issues/1218)) ([0ebcd11](https://github.com/anilcharles/Requara/commit/0ebcd11de5269994e54a4b476c6d60ac97453848))
* **site:** copy-and-run Compose file and example Helm values on the self-host page ([#1220](https://github.com/anilcharles/Requara/issues/1220)) ([9102a5a](https://github.com/anilcharles/Requara/commit/9102a5af0c110bc51525911b6e538adb23a14591))


### Bug Fixes

* **desktop,web:** dock the Console inside the work panel ([#1222](https://github.com/anilcharles/Requara/issues/1222)) ([c50fbd8](https://github.com/anilcharles/Requara/commit/c50fbd844d3c3505fc2d3fec7833e39b38e7caf9))
* **server,desktop,cli:** the chat adds a request where asked and says when it has no answer ([#1230](https://github.com/anilcharles/Requara/issues/1230)) ([a8acc76](https://github.com/anilcharles/Requara/commit/a8acc76449fa05435165df9ccef6956bc168e3af))
* **server:** response body storage can use an https:// endpoint, and the website shows every store choice ([#1216](https://github.com/anilcharles/Requara/issues/1216)) ([927b069](https://github.com/anilcharles/Requara/commit/927b069908108c97f0b9a5fa769fb7f20031bb16))

## [1.3.0](https://github.com/anilcharles/Requara/compare/server-v1.2.0...server-v1.3.0) (2026-12-25)


### Features

* **web,desktop,server:** version history for environments and collection settings ([#1209](https://github.com/anilcharles/Requara/issues/1209)) ([cbd83a3](https://github.com/anilcharles/Requara/commit/cbd83a384163a657fb6b0539259143fd5499724b))
* **web,server:** update an API from its OpenAPI file in My workspace ([#1211](https://github.com/anilcharles/Requara/issues/1211)) ([d7c8138](https://github.com/anilcharles/Requara/commit/d7c8138c428681309519d1f423e1cfeefedd7eca))


### Bug Fixes

* **desktop,web:** keep the keyboard in the dialog that is open ([#1214](https://github.com/anilcharles/Requara/issues/1214)) ([9ffa4cf](https://github.com/anilcharles/Requara/commit/9ffa4cfa98c2df9c95f5666d12dc64804f5446cc))
* **server,web:** name the secret store in use, and let Compose use your own OpenBao or Vault ([#1199](https://github.com/anilcharles/Requara/issues/1199)) ([59c557f](https://github.com/anilcharles/Requara/commit/59c557fb62ec0ccf62d44ddac38d17fc39c61f8b))
* **server:** build the image without two cargos unpacking at once ([#1190](https://github.com/anilcharles/Requara/issues/1190)) ([c0832ec](https://github.com/anilcharles/Requara/commit/c0832ec48cf4ddfc619d4ab73925e79952e075d9))
* **web,desktop,server,site:** publish text-only API changes, and close gaps in the features of 1.2.0 ([#1212](https://github.com/anilcharles/Requara/issues/1212)) ([b5c6c15](https://github.com/anilcharles/Requara/commit/b5c6c155ce8f1b5f994703689d5e0425073c249e))

## [1.2.0](https://github.com/anilcharles/Requara/compare/server-v1.1.0...server-v1.2.0) (2026-12-25)


### Features

* **cli:** a GitHub Action that runs a Requara collection ([#1138](https://github.com/anilcharles/Requara/issues/1138)) ([4d373b1](https://github.com/anilcharles/Requara/commit/4d373b1b56edfbd259f84907227a730ec997c54b))
* **server,desktop:** let Ask Requara search requests in large workspaces ([#1124](https://github.com/anilcharles/Requara/issues/1124)) ([30ceddb](https://github.com/anilcharles/Requara/commit/30ceddbb162a6c6b453b8d6f05e57ef36d41bccf)), closes [#1109](https://github.com/anilcharles/Requara/issues/1109)
* **server,helm:** choose where secrets are kept (OpenBao, Vault, Kubernetes, AWS, Azure, Google) ([#1146](https://github.com/anilcharles/Requara/issues/1146)) ([6fdd5c2](https://github.com/anilcharles/Requara/commit/6fdd5c22625bb4e418bb24e9789d5b8384b11e2c))
* **web,desktop,server:** import Bruno and Insomnia collections ([#1142](https://github.com/anilcharles/Requara/issues/1142)) ([eb81444](https://github.com/anilcharles/Requara/commit/eb814447ec17ce2ecb525ff0be325de33ee26e02))
* **web,desktop,server:** update an API from its OpenAPI file ([#1143](https://github.com/anilcharles/Requara/issues/1143)) ([5d882b8](https://github.com/anilcharles/Requara/commit/5d882b81f6a5e66d1d58a97b0c8030f3206002da))
* **web,desktop,server:** version history for saved requests ([#1144](https://github.com/anilcharles/Requara/issues/1144)) ([4b181d8](https://github.com/anilcharles/Requara/commit/4b181d8ae3830d5b58dc134b22fb9b4c300faa08))
* **web,server:** delete a single request, and keep the sidebar in step ([#1182](https://github.com/anilcharles/Requara/issues/1182)) ([65d7520](https://github.com/anilcharles/Requara/commit/65d7520559d415bac957f28939d105aa9651a3c8))
* **web:** design and publish an API in the web app ([#1134](https://github.com/anilcharles/Requara/issues/1134)) ([52d7376](https://github.com/anilcharles/Requara/commit/52d73763c0934382a4e3d46dbf5903ff29e59fa0))
* **web:** show an API's reference page in the web app ([#1132](https://github.com/anilcharles/Requara/issues/1132)) ([f916932](https://github.com/anilcharles/Requara/commit/f91693237c7755c6390065680b054ea6c3774f41))


### Bug Fixes

* **desktop,server:** keep request settings, files and WebSocket requests when moving and exporting ([#1122](https://github.com/anilcharles/Requara/issues/1122)) ([520dbed](https://github.com/anilcharles/Requara/commit/520dbedee4e218045420262d7ac754bd9651b3a2)), closes [#1102](https://github.com/anilcharles/Requara/issues/1102)
* **desktop,site,server,web:** close menus with Escape, taller editors, and a clearer audit log ([#1188](https://github.com/anilcharles/Requara/issues/1188)) ([0852652](https://github.com/anilcharles/Requara/commit/0852652c59e2b82991aeb1491b53b78497ba878c))
* **server,cli:** runs that pass without running, lost edits and other bugs of the second code review ([#1175](https://github.com/anilcharles/Requara/issues/1175)) ([c6730d8](https://github.com/anilcharles/Requara/commit/c6730d8c97ae426d79ba23ee78191b29c2576858))
* **server,desktop:** show every change in Ask Requara's preview and keep attached files private ([#1121](https://github.com/anilcharles/Requara/issues/1121)) ([054f239](https://github.com/anilcharles/Requara/commit/054f239534054f76e22e636a1641671dc2629733)), closes [#1103](https://github.com/anilcharles/Requara/issues/1103) [#1104](https://github.com/anilcharles/Requara/issues/1104)
* **server,web:** editing an endpoint keeps what the field table doesn't show ([#1187](https://github.com/anilcharles/Requara/issues/1187)) ([a22a469](https://github.com/anilcharles/Requara/commit/a22a469b5f70b93aac62db05dfe78a346cfed956)), closes [#1186](https://github.com/anilcharles/Requara/issues/1186)
* **server:** cloud keys checked before use, and secrets that move back or between clouds ([#1185](https://github.com/anilcharles/Requara/issues/1185)) ([5b6278d](https://github.com/anilcharles/Requara/commit/5b6278db0831f44a9f6f931ee145ccdf32d4d822))
* **server:** limit what a files .zip unpacks to and refuse all special-purpose addresses ([#1118](https://github.com/anilcharles/Requara/issues/1118)) ([efc1ebb](https://github.com/anilcharles/Requara/commit/efc1ebbdd9da54cc5aefa2192095101ab02ceb94)), closes [#1105](https://github.com/anilcharles/Requara/issues/1105) [#1108](https://github.com/anilcharles/Requara/issues/1108)
* **server:** limit what an imported API description holds once read ([#1120](https://github.com/anilcharles/Requara/issues/1120)) ([a934cfb](https://github.com/anilcharles/Requara/commit/a934cfbd5c68578df71c1ac41c8ccfeb65b1316e)), closes [#1119](https://github.com/anilcharles/Requara/issues/1119)
* **server:** run monitors at the same time and find a free address for new mock servers ([#1130](https://github.com/anilcharles/Requara/issues/1130)) ([4ce0b5e](https://github.com/anilcharles/Requara/commit/4ce0b5e11858a81f4dccabd04e2ae13b73a90daa))
* **web:** don't name a Scratch folder over a WebSocket request in a collection ([#1145](https://github.com/anilcharles/Requara/issues/1145)) ([a73d5ea](https://github.com/anilcharles/Requara/commit/a73d5ea3bfa7aaf89ed62d6e88ff2ff1fe1531ea))
* **web:** make the app usable on a phone and in a narrow window ([#1129](https://github.com/anilcharles/Requara/issues/1129)) ([542ca2c](https://github.com/anilcharles/Requara/commit/542ca2cb185cc04016b56dd147f021c24ab7cf12))

## [1.1.0](https://github.com/anilcharles/Requara/compare/server-v1.0.0...server-v1.1.0) (2026-12-24)


### Features

* ask about the open workspace in the app, with previews of every change ([#1085](https://github.com/anilcharles/Requara/issues/1085)) ([48f305a](https://github.com/anilcharles/Requara/commit/48f305ae2000a88320cd5a6929250051a39fa423))
* **desktop:** Ask Requara, with your own providers on this computer ([#1089](https://github.com/anilcharles/Requara/issues/1089)) ([eb915ae](https://github.com/anilcharles/Requara/commit/eb915ae0aaa88dded0d0bf39b332cc399768d63b))


### Bug Fixes

* **server:** a Helm upgrade no longer drops requests ([#1086](https://github.com/anilcharles/Requara/issues/1086)) ([4e51d7a](https://github.com/anilcharles/Requara/commit/4e51d7a8c22f02bf97140620d5e30fdf63fca0d2))
* **server:** the sftp backup says when the host drops the connection ([#1083](https://github.com/anilcharles/Requara/issues/1083)) ([43d3abd](https://github.com/anilcharles/Requara/commit/43d3abd4a7f6c6661c6d47526d19fa46f7cd1bdc))

## [1.0.0](https://github.com/anilcharles/Requara/compare/server-v0.3.0...server-v1.0.0) (2026-12-24)


### ⚠ BREAKING CHANGES

* **server:** the server image now runs the Rust server. Take a pg_dump before you upgrade: coming from 0.3.0 nothing is migrated, so no automatic backup is made. A request that sets no Accept header is sent with "Accept: */*", and the order of sent headers can differ. The server refuses to start with BAO_AGENT_ADDR, BAO_PROXY_ADDR, BAO_HTTP_PROXY or BAO_SRV_LOOKUP set. Some error texts are worded differently. To go back to the Go server, run the image 1.0.0-go (Helm: image.server=go). Steps: https://github.com/anilcharles/requara/blob/main/server/deploy/README.md#upgrading-to-100-the-server-is-now-the-rust-one

### Features

* **server:** Rust APIs routes and collection import and export ([#1054](https://github.com/anilcharles/Requara/issues/1054)) ([d4c51b7](https://github.com/anilcharles/Requara/commit/d4c51b7afe495ae10a7f07ba29aaa5af98e436ce))
* **server:** Rust collections, requests, send, runs and the monitor schedule (part of [#784](https://github.com/anilcharles/Requara/issues/784)) ([#1049](https://github.com/anilcharles/Requara/issues/1049)) ([ab54c7e](https://github.com/anilcharles/Requara/commit/ab54c7e0aeaacc90025bcfe169e47b1059536827))
* **server:** Rust history and cookie routes (part of [#784](https://github.com/anilcharles/Requara/issues/784)) ([#1044](https://github.com/anilcharles/Requara/issues/1044)) ([3713e5e](https://github.com/anilcharles/Requara/commit/3713e5eff8bfd631adf951278306ae7537545816))
* **server:** Rust MCP layer: audit and masking of MCP calls, CLI downloads, Go-like JSON bodies ([#1036](https://github.com/anilcharles/Requara/issues/1036)) ([d6817f3](https://github.com/anilcharles/Requara/commit/d6817f322ef371da5b484cd2b2c4be6e4f06bc7b))
* **server:** Rust OAuth 2.0 routes for the Auth tab and an MCP tool comparison script ([#1056](https://github.com/anilcharles/Requara/issues/1056)) ([b6cba26](https://github.com/anilcharles/Requara/commit/b6cba2611d4628eb34d458faa1311f779bb4af7a))
* **server:** Rust server takes the sftp backup method before a migration (part of [#788](https://github.com/anilcharles/Requara/issues/788)) ([#1060](https://github.com/anilcharles/Requara/issues/1060)) ([54a7506](https://github.com/anilcharles/Requara/commit/54a7506d66bcb409751385aa5b59bbfe8c51dc81))
* **server:** the Rust server is the default; Go is kept one release as a fallback ([#1081](https://github.com/anilcharles/Requara/issues/1081)) ([cf98c54](https://github.com/anilcharles/Requara/commit/cf98c54e6eb0bfb37599d73454e288426536be90)), closes [#788](https://github.com/anilcharles/Requara/issues/788)
* **server:** the Rust server starts storage, jobs, the demo seed and the daily clean-up ([#1040](https://github.com/anilcharles/Requara/issues/1040)) ([2dee82c](https://github.com/anilcharles/Requara/commit/2dee82c8e39aa0b0f50a8a8da83859dbe85647bf))


### Bug Fixes

* **cli:** keep numbers as given in the MCP tools and JSON data files ([#987](https://github.com/anilcharles/Requara/issues/987)) ([0e86302](https://github.com/anilcharles/Requara/commit/0e86302e1f7511ad3c6365f4746095a61615edd0))
* **deps:** update pageant to 0.2.5 and declare the Rust version the server needs ([#1066](https://github.com/anilcharles/Requara/issues/1066)) ([33c7180](https://github.com/anilcharles/Requara/commit/33c718038ddc19a55c072231808ac0a49fb53834)), closes [#1065](https://github.com/anilcharles/Requara/issues/1065)
* **deps:** update wasmtime to 50.0.5 for three security advisories ([#1063](https://github.com/anilcharles/Requara/issues/1063)) ([080adb6](https://github.com/anilcharles/Requara/commit/080adb6282c514cf1b3887179a2b227196c3f9da)), closes [#1062](https://github.com/anilcharles/Requara/issues/1062)
* **server:** a failed OpenBao read at start stops the server instead of removing admins ([#986](https://github.com/anilcharles/Requara/issues/986)) ([836449f](https://github.com/anilcharles/Requara/commit/836449f5975ca38164d4b77f0b11c433a0a07671))
* **server:** a mock server can't be renamed to a blank name ([#1017](https://github.com/anilcharles/Requara/issues/1017)) ([85e5d6a](https://github.com/anilcharles/Requara/commit/85e5d6a1ec83b6690460c02e0f43266be8636732)), closes [#994](https://github.com/anilcharles/Requara/issues/994)
* **server:** a PEM pasted into a single-line variable sends again ([#1004](https://github.com/anilcharles/Requara/issues/1004)) ([5bd1b73](https://github.com/anilcharles/Requara/commit/5bd1b737e09b07f7023b93c14d6bea2c0e3507b6))
* **server:** answers to MCP callers are masked the way History is ([#1012](https://github.com/anilcharles/Requara/issues/1012)) ([3cb3a9d](https://github.com/anilcharles/Requara/commit/3cb3a9dc08bd37c24e3fa538b02c5da45afbaef3)), closes [#980](https://github.com/anilcharles/Requara/issues/980)
* **server:** one more case for the MCP write check ([#1033](https://github.com/anilcharles/Requara/issues/1033)) ([4b50d8b](https://github.com/anilcharles/Requara/commit/4b50d8ba7d2c5b5dd3906ff26318a4a5ea4590df))
* **server:** Rust sends say Connection: close as Go's do; MCP comparison all match ([#1057](https://github.com/anilcharles/Requara/issues/1057)) ([959aad5](https://github.com/anilcharles/Requara/commit/959aad555db0ddcc054870c7ca8e4e23fbb716f7)), closes [#1055](https://github.com/anilcharles/Requara/issues/1055)
* **server:** Rust server matches Go at start, while serving and at stop ([#1058](https://github.com/anilcharles/Requara/issues/1058)) ([fe2df10](https://github.com/anilcharles/Requara/commit/fe2df10bc95046fbc1f46df99839292c919d66fc))
* **server:** show and keep a binary response instead of answering 500 ([#1079](https://github.com/anilcharles/Requara/issues/1079)) ([b2b7276](https://github.com/anilcharles/Requara/commit/b2b72766a65a174a59d1ab75398154b3ac5ec684)), closes [#1076](https://github.com/anilcharles/Requara/issues/1076)
* **server:** the Rust runner no longer lists "Request sent" for a connection that failed ([#1074](https://github.com/anilcharles/Requara/issues/1074)) ([b5ae679](https://github.com/anilcharles/Requara/commit/b5ae6798c0c0622e474655d5e55a9bd50d2c28a4)), closes [#1070](https://github.com/anilcharles/Requara/issues/1070)
* **server:** the Rust runner reports a stuck TLS handshake as Go does ([#1080](https://github.com/anilcharles/Requara/issues/1080)) ([9e32647](https://github.com/anilcharles/Requara/commit/9e326475e9eb431d66956e86d19e846120783dfb))
* **server:** the Rust runner sends requests and reports failures as Go does ([#1077](https://github.com/anilcharles/Requara/issues/1077)) ([8cdac86](https://github.com/anilcharles/Requara/commit/8cdac86c869681105d56fb4eaac62a6168334e2e)), closes [#1072](https://github.com/anilcharles/Requara/issues/1072) [#1073](https://github.com/anilcharles/Requara/issues/1073)
* **server:** the sftp backup handles every kind of known_hosts line, in Go and in Rust ([#1059](https://github.com/anilcharles/Requara/issues/1059)) ([#1061](https://github.com/anilcharles/Requara/issues/1061)) ([4537dcb](https://github.com/anilcharles/Requara/commit/4537dcb77e59cf297cdfe86f689e47e94424292b))
* **web:** a light-theme user no longer sees a dark loading screen on reload ([#1030](https://github.com/anilcharles/Requara/issues/1030)) ([c68cd44](https://github.com/anilcharles/Requara/commit/c68cd44e5401e6554be440fd8cefca3004b88e68)), closes [#998](https://github.com/anilcharles/Requara/issues/998)
* **web:** a two-line toast keeps its 15 px icon, on the first line ([#1020](https://github.com/anilcharles/Requara/issues/1020)) ([c2fad21](https://github.com/anilcharles/Requara/commit/c2fad21fdbcea3c394eb3a65110a8901a103b0da)), closes [#1014](https://github.com/anilcharles/Requara/issues/1014)
* **web:** admin pages: workspace delete confirm, failed loads, keyboard, audit sentences ([#1010](https://github.com/anilcharles/Requara/issues/1010)) ([e88b5b5](https://github.com/anilcharles/Requara/commit/e88b5b5870725960e273d65c11d385ebbc939b52)), closes [#973](https://github.com/anilcharles/Requara/issues/973) [#1001](https://github.com/anilcharles/Requara/issues/1001)
* **web:** APIs page errors, dialogs, Back and long owner names ([#1000](https://github.com/anilcharles/Requara/issues/1000)) ([869cdb9](https://github.com/anilcharles/Requara/commit/869cdb90951517086f7f099ab7db2332f50b2c7a)), closes [#977](https://github.com/anilcharles/Requara/issues/977)
* **web:** Environments keeps secrets on save; load errors, keyboard and 1024 px on Environments and Monitors ([#1006](https://github.com/anilcharles/Requara/issues/1006)) ([653a097](https://github.com/anilcharles/Requara/commit/653a097924ace338bb292f4d14cce781cd69fc38))
* **web:** History and Mock servers show errors, empty filters and lost saves ([#999](https://github.com/anilcharles/Requara/issues/999)) ([8161094](https://github.com/anilcharles/Requara/commit/8161094f7abb72ecc7c68bf6445a771459b4c7d2))
* **web:** My workspace keeps its data across tabs, on full or blocked storage and on plain http ([#1016](https://github.com/anilcharles/Requara/issues/1016)) ([31499bc](https://github.com/anilcharles/Requara/commit/31499bc09ab7db3acbc7a94c97e46f2746bbb456)), closes [#993](https://github.com/anilcharles/Requara/issues/993)
* **web:** one side padding on list and settings pages; APIs header buttons wrap together ([#1029](https://github.com/anilcharles/Requara/issues/1029)) ([80cf473](https://github.com/anilcharles/Requara/commit/80cf4736a864483a0a15f25525ca0546b183238d)), closes [#996](https://github.com/anilcharles/Requara/issues/996) [#1003](https://github.com/anilcharles/Requara/issues/1003)
* **web:** request screen keeps edits, sends once, says what failed and names its controls ([#1025](https://github.com/anilcharles/Requara/issues/1025)) ([47f9c10](https://github.com/anilcharles/Requara/commit/47f9c10f53dabf3c240cd897eada032dc0720646))
* **web:** Runner, collection settings, collection actions and Copy to team ([#1008](https://github.com/anilcharles/Requara/issues/1008)) ([c1762a3](https://github.com/anilcharles/Requara/commit/c1762a3d9da2196ec8c92d77f4403174794e2326)), closes [#978](https://github.com/anilcharles/Requara/issues/978)
* **web:** Settings and sign-in: keyboard, signed-out states and hidden failures ([#1034](https://github.com/anilcharles/Requara/issues/1034)) ([8051312](https://github.com/anilcharles/Requara/commit/8051312dd6eb4342a833c8d47eec2c17a3d76b97))
* **web:** shell, sharing and command palette: names, keyboard access and silent failures ([#1013](https://github.com/anilcharles/Requara/issues/1013)) ([166fa79](https://github.com/anilcharles/Requara/commit/166fa79bbff8c7d66d3d3ba4f71d71481b60fe0d))
* **web:** the response status stays whole while the tab row can still give way ([#1045](https://github.com/anilcharles/Requara/issues/1045)) ([ab72a3f](https://github.com/anilcharles/Requara/commit/ab72a3fc52ec56dbdd71659e60eb8febc7707bce)), closes [#1043](https://github.com/anilcharles/Requara/issues/1043)
* **web:** ui kit contrast, keyboard focus and control names ([#1002](https://github.com/anilcharles/Requara/issues/1002)) ([0ded034](https://github.com/anilcharles/Requara/commit/0ded034e3b671ea36bd78f9d4de21eb18d5b05be))

## [0.3.0](https://github.com/anilcharles/Requara/compare/server-v0.2.0...server-v0.3.0) (2026-12-14)


### Features

* **server:** Rust /auth/login and /auth/callback ([#935](https://github.com/anilcharles/Requara/issues/935)) ([29c09f8](https://github.com/anilcharles/Requara/commit/29c09f8a4c1852fd3303df7d391c07d05a3e138b))
* **server:** Rust admin, audit, SCIM and instance routes ([#953](https://github.com/anilcharles/Requara/issues/953)) ([57850d4](https://github.com/anilcharles/Requara/commit/57850d45f869ea8523b61bf720bfae1e6a7c4319))
* **server:** Rust email sign-in routes (part of [#782](https://github.com/anilcharles/Requara/issues/782)) ([#937](https://github.com/anilcharles/Requara/issues/937)) ([039b897](https://github.com/anilcharles/Requara/commit/039b8972cd538d8be87386710c7f02027a31d582))
* **server:** Rust environment and variable routes ([#969](https://github.com/anilcharles/Requara/issues/969)) ([e4480ea](https://github.com/anilcharles/Requara/commit/e4480ea30dc7f8790fae8995d97d3bb6764c9bd9))
* **server:** Rust mock servers routes ([#954](https://github.com/anilcharles/Requara/issues/954)) ([b1922c4](https://github.com/anilcharles/Requara/commit/b1922c46616c10bf6de05e6fadfe9c302e5ba25e))
* **server:** Rust monitor routes ([#961](https://github.com/anilcharles/Requara/issues/961)) ([4165d12](https://github.com/anilcharles/Requara/commit/4165d124a118584d1e1d15b34b26ff081eb29eb8))
* **server:** Rust runner timeline records connect, TLS and request-sent phases ([#950](https://github.com/anilcharles/Requara/issues/950)) ([f3d877b](https://github.com/anilcharles/Requara/commit/f3d877b8aba569b24c84d90b04ca0d7b16481ebb)), closes [#904](https://github.com/anilcharles/Requara/issues/904)
* **server:** Rust runs SyncAdmins at start (part of [#782](https://github.com/anilcharles/Requara/issues/782)) ([#944](https://github.com/anilcharles/Requara/issues/944)) ([14d5d7d](https://github.com/anilcharles/Requara/commit/14d5d7d3683c329b6bcd164dffbacd51c2d8f67e))
* **server:** Rust SAML sign-in routes (part of [#782](https://github.com/anilcharles/Requara/issues/782)) ([#952](https://github.com/anilcharles/Requara/issues/952)) ([cf7ba25](https://github.com/anilcharles/Requara/commit/cf7ba25266a6bb956ac333e7ec3031398c513e44))
* **server:** Rust sessions and API key routes (part of [#782](https://github.com/anilcharles/Requara/issues/782)) ([#942](https://github.com/anilcharles/Requara/issues/942)) ([1d8ad00](https://github.com/anilcharles/Requara/commit/1d8ad00b1fde1b36b438e4931011c5a38bd874ad))
* **server:** Rust version, providers, desktop token, logout, me and preferences routes ([#925](https://github.com/anilcharles/Requara/issues/925)) ([f010f79](https://github.com/anilcharles/Requara/commit/f010f791e4db89f5c50948b8329a50531d9bd922))
* **server:** Rust workspace and member routes ([#962](https://github.com/anilcharles/Requara/issues/962)) ([40df503](https://github.com/anilcharles/Requara/commit/40df503dc85b30c6b7b44d41ba547b58da408711))


### Bug Fixes

* restore [#955](https://github.com/anilcharles/Requara/issues/955)-[#957](https://github.com/anilcharles/Requara/issues/957) changes lost in the [#954](https://github.com/anilcharles/Requara/issues/954) merge ([#958](https://github.com/anilcharles/Requara/issues/958)) ([fb8931a](https://github.com/anilcharles/Requara/commit/fb8931a3c2ddc3401d4febf8c0e3f6f688b3d522))
* **server:** monitors accept only targets in the caller's workspace ([#960](https://github.com/anilcharles/Requara/issues/960)) ([3ad52ce](https://github.com/anilcharles/Requara/commit/3ad52ce8cf38f9770ef0ca050284861f1ba05878))
* **server:** Rust parity test builds the real router; JSON errors use Go wording ([#957](https://github.com/anilcharles/Requara/issues/957)) ([ceaa60b](https://github.com/anilcharles/Requara/commit/ceaa60b78e5eddb87c73171a99d49fe0c1de92e9))
* **server:** saving variables keeps stored secrets; requests stay in their workspace; API save errors are 500s ([#956](https://github.com/anilcharles/Requara/issues/956)) ([887c88a](https://github.com/anilcharles/Requara/commit/887c88a2574216691894e17ac55375ba9b4424f9))
* **web:** Environment and mock-name columns no longer clip at 960 px ([#938](https://github.com/anilcharles/Requara/issues/938)) ([47be2d7](https://github.com/anilcharles/Requara/commit/47be2d77438b4301f855a629cf575c0f149c8aa8)), closes [#932](https://github.com/anilcharles/Requara/issues/932)

## [0.2.0](https://github.com/anilcharles/Requara/compare/server-v0.1.8...server-v0.2.0) (2026-12-12)


### Features

* **server:** phase 0 of the Rust server: scaffold, migrations, route list, parity harness ([#814](https://github.com/anilcharles/Requara/issues/814)) ([da03fc2](https://github.com/anilcharles/Requara/commit/da03fc2408d9c72bb5fcd11502062f206f324751))
* **server:** port the job queue, live events hub and S3 storage to Rust ([#843](https://github.com/anilcharles/Requara/issues/843)) ([1de388b](https://github.com/anilcharles/Requara/commit/1de388bc942446d85dd7bed0de5e98966697ef79))
* **server:** SAML sign-in steps run in the spec-tools sidecar ([#820](https://github.com/anilcharles/Requara/issues/820)) ([#845](https://github.com/anilcharles/Requara/issues/845)) ([55a43c8](https://github.com/anilcharles/Requara/commit/55a43c8e264b0b69429744f6697f0b095462b8d7))
* **server:** serve the web UI from the Rust server ([#855](https://github.com/anilcharles/Requara/issues/855)) ([3e2935d](https://github.com/anilcharles/Requara/commit/3e2935de3e7aeaf15ef349d3f79c5cbe29e33afd))
* **server:** spec-tools sidecar serves vacuum lint and oasdiff ([#819](https://github.com/anilcharles/Requara/issues/819)) ([#822](https://github.com/anilcharles/Requara/issues/822)) ([8d70917](https://github.com/anilcharles/Requara/commit/8d709179a72c2d52967fe625120ffe84051023d5))


### Bug Fixes

* **server:** a JWT payload of null is an error, not a panic ([#834](https://github.com/anilcharles/Requara/issues/834)) ([895ca3b](https://github.com/anilcharles/Requara/commit/895ca3b5cb674025f3fc3e3ef96d178f71d9487e)), closes [#827](https://github.com/anilcharles/Requara/issues/827)
* **server:** a wrong method on a route is the chi 405 with Allow in Rust ([#910](https://github.com/anilcharles/Requara/issues/910)) ([9a4f755](https://github.com/anilcharles/Requara/commit/9a4f755c2f5eee4439ec76552ac3cb7f38635a3c)), closes [#907](https://github.com/anilcharles/Requara/issues/907)
* **server:** backup check finds the goose version table through search_path ([#798](https://github.com/anilcharles/Requara/issues/798)) ([15efdf0](https://github.com/anilcharles/Requara/commit/15efdf0458d4771b713b8ab05a02acfb813afa20)), closes [#792](https://github.com/anilcharles/Requara/issues/792)
* **server:** copy qjs.wasm into the Rust image build ([#899](https://github.com/anilcharles/Requara/issues/899)) ([2458728](https://github.com/anilcharles/Requara/commit/2458728f52f21cc770d027aa843757dae411fc3a))
* **server:** restore the Rust web UI wiring dropped by [#859](https://github.com/anilcharles/Requara/issues/859) ([#900](https://github.com/anilcharles/Requara/issues/900)) ([3931c63](https://github.com/anilcharles/Requara/commit/3931c63e3308d5972270406987051b191c2e147b))
* **server:** River maintenance on the Rust job client: leader lock, LISTEN wake-up, retry jitter ([#884](https://github.com/anilcharles/Requara/issues/884)) ([6c676b4](https://github.com/anilcharles/Requara/commit/6c676b460cb33538cf2c1b47953acbd3727c8453))
* **server:** runner cookie hosts, host and path matching and SSE replacement match Go ([#906](https://github.com/anilcharles/Requara/issues/906)) ([b971a00](https://github.com/anilcharles/Requara/commit/b971a00e91b13d85f18d5fbdb34a272ab3f7bea8))
* **server:** runner Digest header quotes its values, Max-Age cannot overflow ([#874](https://github.com/anilcharles/Requara/issues/874)) ([247ac35](https://github.com/anilcharles/Requara/commit/247ac359f7b981a4682567c93993681389422e3d))
* **server:** runner proxies accept socks5 as Go does ([#905](https://github.com/anilcharles/Requara/issues/905)) ([409f15b](https://github.com/anilcharles/Requara/commit/409f15bd6d69cff73ef257355455a4d059752b96))
* **server:** Rust authorize URL parses and writes back like Go url.Parse ([#890](https://github.com/anilcharles/Requara/issues/890)) ([470a618](https://github.com/anilcharles/Requara/commit/470a6185712943c34bbc89b8ff7bfafd26e4d3cc))
* **server:** Rust runner Digest header quotes its values as Go does ([#882](https://github.com/anilcharles/Requara/issues/882)) ([534b4ec](https://github.com/anilcharles/Requara/commit/534b4ece6da64cca002ffbe5d34c8bc783bc9f06))
* **server:** Rust spec parse refuses what kin-openapi refuses, with its text ([#885](https://github.com/anilcharles/Requara/issues/885)) ([945d80f](https://github.com/anilcharles/Requara/commit/945d80f23e14dab1815f58dd00431854f143b34a))
* **server:** the runner's SSE reader counts only the bytes it parsed ([#832](https://github.com/anilcharles/Requara/issues/832)) ([f5e152f](https://github.com/anilcharles/Requara/commit/f5e152ff6c4630e815e76949573c825294729ffb))
* **server:** token answers pass Go's JSON scanner and deep answers read on a big stack (Part of [#816](https://github.com/anilcharles/Requara/issues/816)) ([#871](https://github.com/anilcharles/Requara/issues/871)) ([563ffa0](https://github.com/anilcharles/Requara/commit/563ffa06aabb6b5c6530394b41b61d723f28c958))
* **server:** write the runner's deleted-cookie time in UTC ([#829](https://github.com/anilcharles/Requara/issues/829)) ([297df74](https://github.com/anilcharles/Requara/commit/297df7403cb385317d76728c8b68fdbe5d1a69ba))
* **web:** History fits all six columns at 960 px ([#920](https://github.com/anilcharles/Requara/issues/920)) ([dd1022d](https://github.com/anilcharles/Requara/commit/dd1022dd0f6d01cf38181f69b6763fd8bf5498d0))
* **web:** share dialog avatars use the kit Avatar colour ([#872](https://github.com/anilcharles/Requara/issues/872)) ([472a3f1](https://github.com/anilcharles/Requara/commit/472a3f14f55015e463743c0821297c49e2ad0c6e))
* **web:** share dialog role picker uses the 2px focus ring ([#841](https://github.com/anilcharles/Requara/issues/841)) ([b273de2](https://github.com/anilcharles/Requara/commit/b273de29b1a34933ec09e6f2f9f968b32e6df05b))

## [0.1.8](https://github.com/anilcharles/Requara/compare/server-v0.1.7...server-v0.1.8) (2026-12-11)


### Features

* **web:** sign-in provider logos ([#763](https://github.com/anilcharles/Requara/issues/763)) ([647462d](https://github.com/anilcharles/Requara/commit/647462d63d5309a63e2cb734bd9c42ed8a951221))


### Bug Fixes

* **ci:** the web image build gets the shared branding/ folder as a named context ([#773](https://github.com/anilcharles/Requara/issues/773)) ([4e9efe6](https://github.com/anilcharles/Requara/commit/4e9efe6ecb1f669893f92791cbd468ab19e5632e)), closes [#770](https://github.com/anilcharles/Requara/issues/770)
* **web:** console toolbar at narrow widths shows the short count, Esc clears the search first ([#774](https://github.com/anilcharles/Requara/issues/774)) ([4de25e3](https://github.com/anilcharles/Requara/commit/4de25e39cca05a8bd9636ef23d8f1e3b188d6a3b))
* **web:** danger button fill is #b91c1c in both themes; add --rq-ok-soft tint ([#779](https://github.com/anilcharles/Requara/issues/779)) ([49665ef](https://github.com/anilcharles/Requara/commit/49665ef6e418a02395bd3dfdefcc75002e0b56a8))
* **web:** focus is a 1 px text-colour edge on inputs, URL bar and editors (option N) ([#775](https://github.com/anilcharles/Requara/issues/775)) ([462dde3](https://github.com/anilcharles/Requara/commit/462dde30ccd75459a1e1d798c72f0437182bba2e))
* **web:** keep the console bar visible when the console is closed ([#767](https://github.com/anilcharles/Requara/issues/767)) ([0c87923](https://github.com/anilcharles/Requara/commit/0c87923009c81a120a4be2f16364c7ab13f9bc09))

## [0.1.7](https://github.com/anilcharles/Requara/compare/server-v0.1.6...server-v0.1.7) (2026-12-11)


### Bug Fixes

* **server:** build with Go 1.26.12 and x/net v0.64.0 ([#741](https://github.com/anilcharles/Requara/issues/741)) ([3974dea](https://github.com/anilcharles/Requara/commit/3974dea62f52793e7a6530265771e64a6d9afe0b))
* **web:** a cut table cell shows its full text to keyboard and touch users ([#677](https://github.com/anilcharles/Requara/issues/677)) ([04392e3](https://github.com/anilcharles/Requara/commit/04392e3aef4deedfa5296bd411c48f386be9a4de))
* **web:** mock the environments list and hold the send in flight in Requests test ([#748](https://github.com/anilcharles/Requara/issues/748)) ([6586f37](https://github.com/anilcharles/Requara/commit/6586f37a501d7f9d9c986c0b965c7930d466bd7f)), closes [#743](https://github.com/anilcharles/Requara/issues/743)

## [0.1.6](https://github.com/anilcharles/Requara/compare/server-v0.1.6-beta.3...server-v0.1.6) (2026-12-10)


### Bug Fixes

* **web:** a signed-out send says when the engine is starting and what went wrong if it can't load ([#723](https://github.com/anilcharles/Requara/issues/723)) ([45be7b0](https://github.com/anilcharles/Requara/commit/45be7b036805aa34eeeb2600b2367933ecb576b5))
* **web:** admin tables fit narrow panes; Last used hides below 900 px on tokens ([#724](https://github.com/anilcharles/Requara/issues/724)) ([454ecff](https://github.com/anilcharles/Requara/commit/454ecff2a36dc5be3ebe59d85a09d6e902101223))
* **web:** History subtitle says which secrets are redacted ([#729](https://github.com/anilcharles/Requara/issues/729)) ([220da7c](https://github.com/anilcharles/Requara/commit/220da7caacae74082c3199d02c19fba64c021117))
* **web:** request settings and response header, one branch ([#717](https://github.com/anilcharles/Requara/issues/717)) ([8ae80bd](https://github.com/anilcharles/Requara/commit/8ae80bd9c63c199878eba45d20d573ea5f7257ec))
* **web:** signed-out /signin keeps the theme the visitor chose ([#728](https://github.com/anilcharles/Requara/issues/728)) ([884b2e5](https://github.com/anilcharles/Requara/commit/884b2e5df2a2e54bce8fd9841cba41b793776beb)), closes [#727](https://github.com/anilcharles/Requara/issues/727)

## [0.1.6-beta.3](https://github.com/anilcharles/Requara/compare/server-v0.1.6-beta.2...server-v0.1.6-beta.3) (2026-12-10)


### Features

* **dev:** add a Fieldline Logistics Keycloak realm for local sign-in ([#629](https://github.com/anilcharles/Requara/issues/629)) ([7c9e871](https://github.com/anilcharles/Requara/commit/7c9e8712236238c419534a1db8f23ea83eb77da9))
* **web:** after Cancel, the response pane says "Cancelled after N s." ([#630](https://github.com/anilcharles/Requara/issues/630)) ([a6acb73](https://github.com/anilcharles/Requara/commit/a6acb73bf8e43e0fb6d77027c76cac0e53dea7a0)), closes [#473](https://github.com/anilcharles/Requara/issues/473)
* **web:** open in desktop app from the account menu and sign-in page ([#678](https://github.com/anilcharles/Requara/issues/678)) ([4343bad](https://github.com/anilcharles/Requara/commit/4343bad13f9eceb4e1769215bcf6c2c2b93d2948))


### Bug Fixes

* **brand:** the logo dot is the accent blue [#3](https://github.com/anilcharles/Requara/issues/3)D8BFF, not indigo ([#713](https://github.com/anilcharles/Requara/issues/713)) ([82118a7](https://github.com/anilcharles/Requara/commit/82118a75c90b3762ca8508173b5b916bde7b61ff))
* **server:** a worktree's server reads its own OpenBao secret id, not the main checkout's ([#715](https://github.com/anilcharles/Requara/issues/715)) ([2fea422](https://github.com/anilcharles/Requara/commit/2fea422dea8bfa3d007224d25ff7d17dd9343ec4))
* **web:** --rq-text-muted and --rq-dim take the color.md palette values ([#679](https://github.com/anilcharles/Requara/issues/679)) ([17af74c](https://github.com/anilcharles/Requara/commit/17af74cf719b1e8fd1cd83864508be016356c3ba)), closes [#674](https://github.com/anilcharles/Requara/issues/674)
* **web:** 2xx status text uses --rq-ok-text, the dot keeps --rq-ok ([#692](https://github.com/anilcharles/Requara/issues/692)) ([f4380d9](https://github.com/anilcharles/Requara/commit/f4380d98f862341597c95e79a0ea5b1b6ea95eab)), closes [#672](https://github.com/anilcharles/Requara/issues/672)
* **web:** Admin Users name and email fit on one line, and the user drawer tables don't overprint ([#696](https://github.com/anilcharles/Requara/issues/696)) ([3a96743](https://github.com/anilcharles/Requara/commit/3a96743f147316c5d7761f2e226508581fd68ca2))
* **web:** API key dialog offers the environments and History scopes ([#621](https://github.com/anilcharles/Requara/issues/621)) ([52401fb](https://github.com/anilcharles/Requara/commit/52401fb72258c539ee72ea795880b97f61862779)), closes [#511](https://github.com/anilcharles/Requara/issues/511)
* **web:** APIs table fits 1440 and hides its least useful columns in narrow panes ([#664](https://github.com/anilcharles/Requara/issues/664)) ([aea3baf](https://github.com/anilcharles/Requara/commit/aea3baf10b8097424c447b1f1debbba3afc45e2a))
* **web:** closing a drawer returns focus to the element that opened it ([#670](https://github.com/anilcharles/Requara/issues/670)) ([186ff69](https://github.com/anilcharles/Requara/commit/186ff69daa8107ba0e9ba188432c7a7dda0924b1)), closes [#627](https://github.com/anilcharles/Requara/issues/627)
* **web:** draw the logo ring with stroke 5, as the brand SVG does ([#636](https://github.com/anilcharles/Requara/issues/636)) ([14ed114](https://github.com/anilcharles/Requara/commit/14ed114d368486267310ce4670fe0fdb58fc640a)), closes [#496](https://github.com/anilcharles/Requara/issues/496)
* **web:** History: a failed send reads Failed; table cells use the 18 px body line ([#693](https://github.com/anilcharles/Requara/issues/693)) ([96ac3cd](https://github.com/anilcharles/Requara/commit/96ac3cd4335fa0c4c7e46ba28f8bc0a8e61e0e71))
* **web:** Install it downloads requara-cli for this computer ([#645](https://github.com/anilcharles/Requara/issues/645)) ([d6e89fc](https://github.com/anilcharles/Requara/commit/d6e89fcabcf23371cde2f6e65e2a5b41d82d9ac0))
* **web:** keep the Account id and its copy icon on one line in the user drawer ([#634](https://github.com/anilcharles/Requara/issues/634)) ([5cfa4e0](https://github.com/anilcharles/Requara/commit/5cfa4e00c5c1cac35ec6f2add142e9e31d058c59)), closes [#527](https://github.com/anilcharles/Requara/issues/527)
* **web:** kit affix input and InputNumber get the approved field style ([#688](https://github.com/anilcharles/Requara/issues/688)) ([734219b](https://github.com/anilcharles/Requara/commit/734219b9d58a8a35c196ff54058f809fedd51c41))
* **web:** kit fields pass aria and clamp through; Select trigger is aria-invalid on error ([#697](https://github.com/anilcharles/Requara/issues/697)) ([3dfc056](https://github.com/anilcharles/Requara/commit/3dfc05605bcf0784e1c92c2dbb9054c6b6e2e341))
* **web:** kit fields, tokens and menu shadow to design/system.md ([#622](https://github.com/anilcharles/Requara/issues/622)) ([9b59297](https://github.com/anilcharles/Requara/commit/9b59297b4b8395a5974fe5b5c47004f730eafc43)), closes [#574](https://github.com/anilcharles/Requara/issues/574) [#575](https://github.com/anilcharles/Requara/issues/575) [#576](https://github.com/anilcharles/Requara/issues/576) [#577](https://github.com/anilcharles/Requara/issues/577) [#579](https://github.com/anilcharles/Requara/issues/579)
* **web:** kit links use the 2 px --rq-focus ring instead of the browser's red one ([#666](https://github.com/anilcharles/Requara/issues/666)) ([539cae0](https://github.com/anilcharles/Requara/commit/539cae077c1798acbdd25fce2c2e36bf73b73449)), closes [#633](https://github.com/anilcharles/Requara/issues/633)
* **web:** kit table row and header heights match the design ([#665](https://github.com/anilcharles/Requara/issues/665)) ([6c52f8c](https://github.com/anilcharles/Requara/commit/6c52f8c17abff32bf081466838b165282547b5db))
* **web:** light-theme green tag text is AA on its tint ([#676](https://github.com/anilcharles/Requara/issues/676)) ([5e8d4ee](https://github.com/anilcharles/Requara/commit/5e8d4ee7843295cfb6776183477953d30c2a4b64)), closes [#620](https://github.com/anilcharles/Requara/issues/620)
* **web:** lock the request Settings switches for viewers ([#628](https://github.com/anilcharles/Requara/issues/628)) ([18cbfdd](https://github.com/anilcharles/Requara/commit/18cbfdd54ef08ab4e481cea37d5852268769bbac)), closes [#548](https://github.com/anilcharles/Requara/issues/548)
* **web:** make Settings the last request tab so it shows as selected ([#619](https://github.com/anilcharles/Requara/issues/619)) ([4906d48](https://github.com/anilcharles/Requara/commit/4906d48c5d218c15e83ddf11c96ee8d8323ec8d4)), closes [#426](https://github.com/anilcharles/Requara/issues/426)
* **web:** Method, StatusTag and kit Select/affix Input to spec ([#648](https://github.com/anilcharles/Requara/issues/648)) ([af6b35f](https://github.com/anilcharles/Requara/commit/af6b35fa8ea0815e080077eff0d82bd06ee250d4)), closes [#508](https://github.com/anilcharles/Requara/issues/508)
* **web:** mock dialog API error says what to do; latency explains itself ([#675](https://github.com/anilcharles/Requara/issues/675)) ([8a0ddb6](https://github.com/anilcharles/Requara/commit/8a0ddb68310c1cadd7b9b354d70e9ae303b1459b))
* **web:** Monitors table keeps its layout's minimum width and scrolls sideways below it ([#694](https://github.com/anilcharles/Requara/issues/694)) ([9f71d42](https://github.com/anilcharles/Requara/commit/9f71d42588667baf39beb4785445a262fa98d2f7))
* **web:** name the code font JetBrains Mono and list it once ([#646](https://github.com/anilcharles/Requara/issues/646)) ([12aa66f](https://github.com/anilcharles/Requara/commit/12aa66f0ff020f809fa8f7272e221471dc233a69))
* **web:** one status colour rule: every 4xx amber, 3xx dim ([#673](https://github.com/anilcharles/Requara/issues/673)) ([1e16270](https://github.com/anilcharles/Requara/commit/1e162702ce62e24120d07abde6eead1de0bc280d)), closes [#513](https://github.com/anilcharles/Requara/issues/513)
* **web:** page titles use the title-page token (20/26, 600, -0.4) ([#714](https://github.com/anilcharles/Requara/issues/714)) ([f6f2f38](https://github.com/anilcharles/Requara/commit/f6f2f38477c4cdc42f5dafc45aabe850bdae71a2))
* **web:** selected tab pill gets a 1px control-line ring in both themes ([#650](https://github.com/anilcharles/Requara/issues/650)) ([0bbdc83](https://github.com/anilcharles/Requara/commit/0bbdc8383f41d4485143dc4e9b389396f1d5fd9d)), closes [#498](https://github.com/anilcharles/Requara/issues/498)
* **web:** size kit table columns to content and keep rows on one line ([#596](https://github.com/anilcharles/Requara/issues/596)) ([834758c](https://github.com/anilcharles/Requara/commit/834758c8acc16b036ba248b8a8ff31fcf1132f7f))
* **web:** the mock dialog's API error names the missing thing, not its placeholder ([#700](https://github.com/anilcharles/Requara/issues/700)) ([2680a52](https://github.com/anilcharles/Requara/commit/2680a525a14597d721f68f12949f6229c4549861)), closes [#578](https://github.com/anilcharles/Requara/issues/578)

## [0.1.6-beta.2](https://github.com/anilcharles/Requara/compare/server-v0.1.6-beta.1...server-v0.1.6-beta.2) (2026-12-09)


### Features

* **web:** MCP access switch and setup panel in Settings ([#387](https://github.com/anilcharles/Requara/issues/387)) ([09f2ba6](https://github.com/anilcharles/Requara/commit/09f2ba691af1a0c471249e7b258234a3bb6b61f9))
* **web:** pick a colour for a new environment ([#567](https://github.com/anilcharles/Requara/issues/567)) ([5676cd3](https://github.com/anilcharles/Requara/commit/5676cd3b2c28d6ec019a60ea700f75d7e19ebeff))


### Bug Fixes

* **server:** audit clearing your own history as history.cleared ([#524](https://github.com/anilcharles/Requara/issues/524)) ([fab8b8b](https://github.com/anilcharles/Requara/commit/fab8b8bdc8625e382bfcadace35c89d6ed444584)), closes [#507](https://github.com/anilcharles/Requara/issues/507)
* **server:** audit writes to environments, mocks, monitors and APIs ([#470](https://github.com/anilcharles/Requara/issues/470)) ([f08ac10](https://github.com/anilcharles/Requara/commit/f08ac10386f049a80cf8ad1495e3216e36a7e03e))
* **server:** concurrent sends no longer lose collection variable changes ([#402](https://github.com/anilcharles/Requara/issues/402)) ([817681a](https://github.com/anilcharles/Requara/commit/817681a194739bc8d9e1f4f584a8e4f65b9dbed0))
* **server:** creating a monitor honours enabled: false ([#400](https://github.com/anilcharles/Requara/issues/400)) ([63df7ab](https://github.com/anilcharles/Requara/commit/63df7ab0828157aa0441a7dc8e5678feff938337))
* **server:** give the self-host bundle its own compose project name ([#503](https://github.com/anilcharles/Requara/issues/503)) ([9928062](https://github.com/anilcharles/Requara/commit/99280624d3d7f91270f77261b4bb327683a58ac9))
* **server:** keep {{variables}} unescaped when a cURL import has a query ([#587](https://github.com/anilcharles/Requara/issues/587)) ([eb4de91](https://github.com/anilcharles/Requara/commit/eb4de91f34f0188d11b48e66c71516580f5e947d)), closes [#571](https://github.com/anilcharles/Requara/issues/571)
* **server:** keep a {{variable}} URL as is when importing cURL ([#572](https://github.com/anilcharles/Requara/issues/572)) ([0f9e272](https://github.com/anilcharles/Requara/commit/0f9e27243f6c692e69a5b6e793e427aa732293cd))
* **server:** keep the typed order of new variables in one PATCH ([#423](https://github.com/anilcharles/Requara/issues/423)) ([58b5ae2](https://github.com/anilcharles/Requara/commit/58b5ae2c7cdfaae0be48441a637f9ecd2a3f71e1)), closes [#412](https://github.com/anilcharles/Requara/issues/412)
* **server:** make API key scopes independent, keeping existing keys' access ([#529](https://github.com/anilcharles/Requara/issues/529)) ([1a793bf](https://github.com/anilcharles/Requara/commit/1a793bf5b5d4f131f533a8cd0b23597523b6ba3e))
* **server:** mask a Basic auth credential echoed back by the endpoint ([#416](https://github.com/anilcharles/Requara/issues/416)) ([97c7bf3](https://github.com/anilcharles/Requara/commit/97c7bf32ff829a4ac09c3cecd9f3d14780555628))
* **server:** name failed MCP audit rows as the handlers do ([#543](https://github.com/anilcharles/Requara/issues/543)) ([5b6ea04](https://github.com/anilcharles/Requara/commit/5b6ea04512ad40d9a5948473308be699487e643f)), closes [#523](https://github.com/anilcharles/Requara/issues/523)
* **server:** one audit row per MCP write, and always audit MCP sends and runs ([#522](https://github.com/anilcharles/Requara/issues/522)) ([06cfa62](https://github.com/anilcharles/Requara/commit/06cfa62d5e3487c711a6e0197df2d91d6614bc8a))
* **web:** build the browser engine before npm run dev when it is missing ([#472](https://github.com/anilcharles/Requara/issues/472)) ([cf63b08](https://github.com/anilcharles/Requara/commit/cf63b0826b813fd4b03cca70deaacacc4668a185)), closes [#448](https://github.com/anilcharles/Requara/issues/448)
* **web:** Cancel stops a send in My workspace ([#475](https://github.com/anilcharles/Requara/issues/475)) ([e940780](https://github.com/anilcharles/Requara/commit/e940780fb4d6ea2edc047f98d084b8261e313ca7))
* **web:** History table follows the table spec ([#506](https://github.com/anilcharles/Requara/issues/506)) ([7029ad2](https://github.com/anilcharles/Requara/commit/7029ad24f493e2fe7c97ee810e54da1c8a9742b2)), closes [#465](https://github.com/anilcharles/Requara/issues/465)
* **web:** honour onCell colSpan in the kit Table so History day headers span the row ([#464](https://github.com/anilcharles/Requara/issues/464)) ([d561712](https://github.com/anilcharles/Requara/commit/d561712748e17e201fadf11445cd45eca7bb3275)), closes [#434](https://github.com/anilcharles/Requara/issues/434)
* **web:** keep dialogs centred while they open ([#471](https://github.com/anilcharles/Requara/issues/471)) ([c7af73a](https://github.com/anilcharles/Requara/commit/c7af73a1808d243e87fdde123e54ed7132a7c89b))
* **web:** keep the /monitors row actions in view at 1440 and 1024 px ([#468](https://github.com/anilcharles/Requara/issues/468)) ([1615a1c](https://github.com/anilcharles/Requara/commit/1615a1c470e6f75e4ade24485c54e3f1469399aa)), closes [#443](https://github.com/anilcharles/Requara/issues/443)
* **web:** keep the admin drawer's sign-in table columns fixed ([#532](https://github.com/anilcharles/Requara/issues/532)) ([8162c50](https://github.com/anilcharles/Requara/commit/8162c509d079b1b9215f2b8b6fcddd00e46605b1))
* **web:** keep the mock server dialog's number fields inside the dialog ([#585](https://github.com/anilcharles/Requara/issues/585)) ([e32cc70](https://github.com/anilcharles/Requara/commit/e32cc70e87d3bee964e5e7d4b319e88b312a3fe5)), closes [#561](https://github.com/anilcharles/Requara/issues/561)
* **web:** keep the request Settings switches inside a narrow request pane ([#390](https://github.com/anilcharles/Requara/issues/390)) ([2c26bc0](https://github.com/anilcharles/Requara/commit/2c26bc000b6289bbbad2ae539a73f7f9b29a204c))
* **web:** keep the tab focus ring whole inside the scrolling tab strip ([#591](https://github.com/anilcharles/Requara/issues/591)) ([6d6bc0c](https://github.com/anilcharles/Requara/commit/6d6bc0cbb308e36f8af3b6b5e6ff3521620b2652))
* **web:** offer runs:write in the MCP access card, off by default ([#549](https://github.com/anilcharles/Requara/issues/549)) ([9ead9a0](https://github.com/anilcharles/Requara/commit/9ead9a01fa974f05e65bb9e2fa77ec31e2c83d87))
* **web:** save environment variables with PATCH so edits by others aren't lost ([#419](https://github.com/anilcharles/Requara/issues/419)) ([1f519dc](https://github.com/anilcharles/Requara/commit/1f519dc2c01cc99521b69d16e5021585ef075296))
* **web:** show not found and empty states for environments ([#533](https://github.com/anilcharles/Requara/issues/533)) ([99a23f1](https://github.com/anilcharles/Requara/commit/99a23f13ab23b5662a31446e19d917ce02d53fa6))
* **web:** show that a narrow tab strip scrolls, and keep the selected tab in view ([#424](https://github.com/anilcharles/Requara/issues/424)) ([792c07c](https://github.com/anilcharles/Requara/commit/792c07cc962a47596cf7ba41fd900a453970d5b5))
* **web:** sign back in by itself after a server outage in My workspace ([#479](https://github.com/anilcharles/Requara/issues/479)) ([20124e8](https://github.com/anilcharles/Requara/commit/20124e83f7097f8f15b68f659993b99af22106c7))
* **web:** sign-in dialog starts on the first option, kit focus ring on close ([#502](https://github.com/anilcharles/Requara/issues/502)) ([2e838e1](https://github.com/anilcharles/Requara/commit/2e838e15893ae3feac005d14511c25691d452b84))
* **web:** stack the request Settings timeout and proxy under their labels in a narrow pane ([#560](https://github.com/anilcharles/Requara/issues/560)) ([2c987b6](https://github.com/anilcharles/Requara/commit/2c987b67c166eb9220c16a523254a7cffff6290a))
* **web:** the History drawer shows the response body ([#500](https://github.com/anilcharles/Requara/issues/500)) ([adb63e5](https://github.com/anilcharles/Requara/commit/adb63e515a31f38047b7a4e9df594b90dfd7c3f6))
* **web:** wait 150 ms before showing send progress ([#505](https://github.com/anilcharles/Requara/issues/505)) ([edc7b25](https://github.com/anilcharles/Requara/commit/edc7b25aa7e6d44613f26ca79853328a985cfb50))

## [0.1.6-beta.1](https://github.com/anilcharles/Requara/compare/server-v0.1.5...server-v0.1.6-beta.1) (2026-12-07)


### Features

* **server:** back up the database before migrating, with a choice of backup method ([#264](https://github.com/anilcharles/Requara/issues/264)) ([5e5af42](https://github.com/anilcharles/Requara/commit/5e5af42280d9a5c936750a52c678071dd1fa830c))
* **server:** back up the database to a remote host over SFTP before an upgrade ([#319](https://github.com/anilcharles/Requara/issues/319)) ([f83afe7](https://github.com/anilcharles/Requara/commit/f83afe754542259a898b33c8f1211f059c186868))
* **server:** back up the database to S3-compatible storage before an upgrade ([#295](https://github.com/anilcharles/Requara/issues/295)) ([ff2626f](https://github.com/anilcharles/Requara/commit/ff2626f49567fba53afd13c4e8194bdf64d429e5))
* **server:** keep only the newest REQUARA_BACKUP_KEEP file backups ([#288](https://github.com/anilcharles/Requara/issues/288)) ([d34f686](https://github.com/anilcharles/Requara/commit/d34f686a2e060bcae69f4f8e8faf5442377fb169)), closes [#276](https://github.com/anilcharles/Requara/issues/276)
* **server:** let a mock server be deleted ([#248](https://github.com/anilcharles/Requara/issues/248)) ([c0da660](https://github.com/anilcharles/Requara/commit/c0da660eb49197484faf0d6536eb6819e21612e4)), closes [#146](https://github.com/anilcharles/Requara/issues/146)
* **server:** MCP server in requara-cli, with write scopes and a per-user MCP access setting ([#355](https://github.com/anilcharles/Requara/issues/355)) ([10a1713](https://github.com/anilcharles/Requara/commit/10a1713c27c795b7e8d61190413a9e9ee952a27b))
* **server:** PATCH environment variables can set enabled, script kind and renames ([#388](https://github.com/anilcharles/Requara/issues/388)) ([ad71478](https://github.com/anilcharles/Requara/commit/ad714785f3e1bdbe27cb765597e08dfb0764832c))
* **web:** delete a mock server from the Mock servers page ([#278](https://github.com/anilcharles/Requara/issues/278)) ([e974c0e](https://github.com/anilcharles/Requara/commit/e974c0eb7e41c33cac23d29a8d1e0c15024437b5)), closes [#247](https://github.com/anilcharles/Requara/issues/247)
* **web:** fade the edge of a scrolling menu that has more items beyond it ([#280](https://github.com/anilcharles/Requara/issues/280)) ([5c9c9a8](https://github.com/anilcharles/Requara/commit/5c9c9a8981043c1687dcc8af06e33046987ca254))


### Bug Fixes

* **agent:** limit how long a client may take to send a request to the local agent ([#137](https://github.com/anilcharles/Requara/issues/137)) ([c6083eb](https://github.com/anilcharles/Requara/commit/c6083eb043555f1b25408757a72e6f8a524d52cf)), closes [#119](https://github.com/anilcharles/Requara/issues/119)
* **dev:** a second web UI on another local port can sign in ([#164](https://github.com/anilcharles/Requara/issues/164)) ([c9e1baf](https://github.com/anilcharles/Requara/commit/c9e1baf6985ee45ea7651f6def3eb08594a2028c)), closes [#147](https://github.com/anilcharles/Requara/issues/147)
* **dev:** a server started from a git worktree finds the dev OpenBao credentials ([#203](https://github.com/anilcharles/Requara/issues/203)) ([ab57795](https://github.com/anilcharles/Requara/commit/ab57795a18e46ce0896b1a82fb79056b7ce0548c)), closes [#165](https://github.com/anilcharles/Requara/issues/165)
* **dev:** e2e-server.sh can sit behind a worktree UI or the built UI for the signed-in tests ([#202](https://github.com/anilcharles/Requara/issues/202)) ([3e72daf](https://github.com/anilcharles/Requara/commit/3e72daf6b67deb04733136158e03bfe531431cc6)), closes [#184](https://github.com/anilcharles/Requara/issues/184)
* **dev:** give the e2e server script its own port variable ([#243](https://github.com/anilcharles/Requara/issues/243)) ([9eed49a](https://github.com/anilcharles/Requara/commit/9eed49a994bc0b6b898d4af384e2dab141082d38)), closes [#206](https://github.com/anilcharles/Requara/issues/206)
* **dev:** start a local server the end-to-end scripts pass against ([#104](https://github.com/anilcharles/Requara/issues/104)) ([eb12a03](https://github.com/anilcharles/Requara/commit/eb12a03511b4890913adc64aef1cb22e2dcdbc24)), closes [#98](https://github.com/anilcharles/Requara/issues/98)
* leave the Authorization header out when the bearer token is empty ([#277](https://github.com/anilcharles/Requara/issues/277)) ([f99661d](https://github.com/anilcharles/Requara/commit/f99661d5be2d4e029a8c9c7ffb9c1c48d4f2f8a6))
* **server:** a malformed multipart upload to the API import is not called too large ([#214](https://github.com/anilcharles/Requara/issues/214)) ([8cbdf80](https://github.com/anilcharles/Requara/commit/8cbdf80ca4ccb30b441965915c2965c88243cf05)), closes [#149](https://github.com/anilcharles/Requara/issues/149)
* **server:** accept a request with attached files up to 10 MB ([#111](https://github.com/anilcharles/Requara/issues/111)) ([f03d803](https://github.com/anilcharles/Requara/commit/f03d803bdcd4b0856dabeb03beae8eb64d7a4232))
* **server:** accept URLs without a scheme ([#251](https://github.com/anilcharles/Requara/issues/251)) ([12e4745](https://github.com/anilcharles/Requara/commit/12e4745a3c8914db0d10e8fca599f5910d6aff99))
* **server:** answer 403 when X-Workspace names a workspace the caller is not a member of ([#110](https://github.com/anilcharles/Requara/issues/110)) ([1c40dba](https://github.com/anilcharles/Requara/commit/1c40dba700b7342cf75772a3fc121fb0623e2a7c)), closes [#88](https://github.com/anilcharles/Requara/issues/88)
* **server:** answer 408 with a plain message when a request body times out, without network addresses ([#189](https://github.com/anilcharles/Requara/issues/189)) ([7cff586](https://github.com/anilcharles/Requara/commit/7cff5866e48e61538b3026062384ad1b48c2a2bc))
* **server:** audit every write made with an API key, not only MCP calls ([#385](https://github.com/anilcharles/Requara/issues/385)) ([9ba6a79](https://github.com/anilcharles/Requara/commit/9ba6a79c0cae9d3bf6d5542451ab40083138c86c))
* **server:** build again: remove the duplicate sortedKeys ([#410](https://github.com/anilcharles/Requara/issues/410)) ([7f01174](https://github.com/anilcharles/Requara/commit/7f01174395a7c2325e40de5404ca01a497d76665))
* **server:** cap script memory at the WebAssembly level; test the memory limit ([#235](https://github.com/anilcharles/Requara/issues/235)) ([18adeca](https://github.com/anilcharles/Requara/commit/18adeca93ce274a44100393203b324ab60a5bf68)), closes [#211](https://github.com/anilcharles/Requara/issues/211)
* **server:** cap the size of an API import upload ([#148](https://github.com/anilcharles/Requara/issues/148)) ([017f6fb](https://github.com/anilcharles/Requara/commit/017f6fbb19cbb7e83f7eb7c36e2bdbd44239d27e)), closes [#126](https://github.com/anilcharles/Requara/issues/126)
* **server:** compile QuickJS outside the first script's time limit ([#223](https://github.com/anilcharles/Requara/issues/223)) ([0862d9b](https://github.com/anilcharles/Requara/commit/0862d9b327f671f6a00a1e0250bca3d553277cf2)), closes [#210](https://github.com/anilcharles/Requara/issues/210)
* **server:** don't name the target's addresses when an import by URL fails ([#228](https://github.com/anilcharles/Requara/issues/228)) ([742dc65](https://github.com/anilcharles/Requara/commit/742dc65215effb003190f52cdc792e2fd11cb0c6)), closes [#191](https://github.com/anilcharles/Requara/issues/191)
* **server:** let users with no workspace save their own preferences ([#389](https://github.com/anilcharles/Requara/issues/389)) ([7fbc4a3](https://github.com/anilcharles/Requara/commit/7fbc4a3db1be6f3660130febee8a554d0162770c)), closes [#371](https://github.com/anilcharles/Requara/issues/371)
* **server:** limit how long a client may take to send a request body ([#128](https://github.com/anilcharles/Requara/issues/128)) ([0419022](https://github.com/anilcharles/Requara/commit/04190220945c42a884872570bd0634afd6931bcf))
* **server:** log a line when the server shuts down on a signal ([#197](https://github.com/anilcharles/Requara/issues/197)) ([ca68401](https://github.com/anilcharles/Requara/commit/ca684017cf5d1cc1d1ff84ec1f7b6bfdca0731f1)), closes [#173](https://github.com/anilcharles/Requara/issues/173)
* **server:** mask a secret echoed in a cookie, keep the real value in the jar ([#415](https://github.com/anilcharles/Requara/issues/415)) ([ae21933](https://github.com/anilcharles/Requara/commit/ae219336f281050c9e6dfbc0db685eb4b267d88c))
* **server:** mask secret values echoed back in responses for every client ([#391](https://github.com/anilcharles/Requara/issues/391)) ([d93ec64](https://github.com/anilcharles/Requara/commit/d93ec6453592b2cd219e4485f5adcbe8bc517926)), closes [#363](https://github.com/anilcharles/Requara/issues/363)
* **server:** name the unset variable when a header API key's name doesn't resolve ([#237](https://github.com/anilcharles/Requara/issues/237)) ([38ad0f2](https://github.com/anilcharles/Requara/commit/38ad0f2d05d491b6d0c8b08f987425977af26422)), closes [#226](https://github.com/anilcharles/Requara/issues/226)
* **server:** refuse sign-in provider ids with unsafe characters at startup ([#155](https://github.com/anilcharles/Requara/issues/155)) ([1bb6300](https://github.com/anilcharles/Requara/commit/1bb630046de6dbcf572fbbade768260cab6c075f)), closes [#133](https://github.com/anilcharles/Requara/issues/133)
* **server:** return the response when the request is deleted mid-send ([#438](https://github.com/anilcharles/Requara/issues/438)) ([73984b9](https://github.com/anilcharles/Requara/commit/73984b94c9249df150f41d74cf7341c67bd0006d)), closes [#403](https://github.com/anilcharles/Requara/issues/403)
* **server:** sandbox tests no longer fail when the machine is busy ([#208](https://github.com/anilcharles/Requara/issues/208)) ([4efd2fa](https://github.com/anilcharles/Requara/commit/4efd2fada1054ed6aa89026cde8ad0b083cfc77b)), closes [#198](https://github.com/anilcharles/Requara/issues/198)
* **server:** seed the demo only in dev, auto-join off and viewer by default ([#327](https://github.com/anilcharles/Requara/issues/327)) ([85b70c9](https://github.com/anilcharles/Requara/commit/85b70c9e1195250c17774cc8a3adb5ed49bac420))
* **server:** send control characters in the URL's path and fragment instead of refusing the URL ([#215](https://github.com/anilcharles/Requara/issues/215)) ([a45d114](https://github.com/anilcharles/Requara/commit/a45d1148eb7c9ab8e952d40214e60cdd5dfc3682)), closes [#200](https://github.com/anilcharles/Requara/issues/200)
* **server:** send the URL's query as typed instead of dropping, sorting and re-encoding it ([#102](https://github.com/anilcharles/Requara/issues/102)) ([4c8a8b1](https://github.com/anilcharles/Requara/commit/4c8a8b1b31d8c8da720120d60c86cf79d578d0ba)), closes [#61](https://github.com/anilcharles/Requara/issues/61)
* **server:** sign AWS requests with the same query that is sent ([#186](https://github.com/anilcharles/Requara/issues/186)) ([3f322aa](https://github.com/anilcharles/Requara/commit/3f322aa161f68bc481eeef9eed16e0bd17c4e746)), closes [#103](https://github.com/anilcharles/Requara/issues/103)
* **server:** sign in to OpenBao again when a Transit call gets 403 ([#313](https://github.com/anilcharles/Requara/issues/313)) ([7e30722](https://github.com/anilcharles/Requara/commit/7e30722b5a24dfe01f04db1f9ee59609e4472d1f)), closes [#307](https://github.com/anilcharles/Requara/issues/307)
* **server:** skip a header API key whose name is empty ([#232](https://github.com/anilcharles/Requara/issues/232)) ([76af531](https://github.com/anilcharles/Requara/commit/76af53170c1f25c3d9e17737331d540ac40ec40b)), closes [#224](https://github.com/anilcharles/Requara/issues/224)
* **server:** stable requara-cli download links via /api/downloads ([#439](https://github.com/anilcharles/Requara/issues/439)) ([8024b5d](https://github.com/anilcharles/Requara/commit/8024b5d0ff8cde390fccdeeabbd0d1ad929bd693))
* **server:** the "couldn't decrypt" message names no cause the server can't see ([#194](https://github.com/anilcharles/Requara/issues/194)) ([f565729](https://github.com/anilcharles/Requara/commit/f56572955e4c6de184144477094c995d2120f029)), closes [#167](https://github.com/anilcharles/Requara/issues/167)
* **server:** trim the URL's surrounding whitespace before sending, like the desktop ([#231](https://github.com/anilcharles/Requara/issues/231)) ([bd10ab5](https://github.com/anilcharles/Requara/commit/bd10ab58512ddff8b086e5734124898d38011eb2)), closes [#204](https://github.com/anilcharles/Requara/issues/204)
* **server:** with Encode URL off, send the query as written and refuse a URL that can't be sent ([#142](https://github.com/anilcharles/Requara/issues/142)) ([c07e130](https://github.com/anilcharles/Requara/commit/c07e130df5703e947f165d379b638645373ea3cf)), closes [#62](https://github.com/anilcharles/Requara/issues/62)
* **server:** with Encode URL on, send a tab or control character in the query percent-encoded ([#199](https://github.com/anilcharles/Requara/issues/199)) ([c083e3c](https://github.com/anilcharles/Requara/commit/c083e3c1865cbe752ffc102d81570a3abdc54e9f)), closes [#131](https://github.com/anilcharles/Requara/issues/131)
* **web:** a Select inside a Form.Item fills the field width like the inputs beside it ([#143](https://github.com/anilcharles/Requara/issues/143)) ([862f178](https://github.com/anilcharles/Requara/commit/862f17876c8ab63b035484d2a44d3a148f8d11f2)), closes [#117](https://github.com/anilcharles/Requara/issues/117)
* **web:** a Select menu is as wide as its trigger ([#118](https://github.com/anilcharles/Requara/issues/118)) ([b677447](https://github.com/anilcharles/Requara/commit/b677447229f05402ff622997f79de77463ee98cd))
* **web:** a Select's menu stays as wide as its field when an option is long ([#183](https://github.com/anilcharles/Requara/issues/183)) ([07c846c](https://github.com/anilcharles/Requara/commit/07c846c9b6e48c7d8f9cdec639773eae1f83eb47)), closes [#144](https://github.com/anilcharles/Requara/issues/144)
* **web:** add the server's default scheme to snippets of URLs without one ([#255](https://github.com/anilcharles/Requara/issues/255)) ([268fd76](https://github.com/anilcharles/Requara/commit/268fd76c4846c40846957b51da3b110880c0ffe4)), closes [#249](https://github.com/anilcharles/Requara/issues/249)
* **web:** admin workspaces tag says 'Auto-join · viewer' ([#331](https://github.com/anilcharles/Requara/issues/331)) ([f06c921](https://github.com/anilcharles/Requara/commit/f06c921b9172e0fd6d844d342115f3da611e5585)), closes [#329](https://github.com/anilcharles/Requara/issues/329)
* **web:** an empty Select says there is nothing to pick ([#287](https://github.com/anilcharles/Requara/issues/287)) ([4779a6d](https://github.com/anilcharles/Requara/commit/4779a6da192671bd37d167e2dac90ab272973361)), closes [#145](https://github.com/anilcharles/Requara/issues/145)
* **web:** an unsaved method change shows in the request's tab and sidebar entry ([#338](https://github.com/anilcharles/Requara/issues/338)) ([9a1c0f2](https://github.com/anilcharles/Requara/commit/9a1c0f219433c95c8b8b4ebcf4d24941fcae9c84)), closes [#336](https://github.com/anilcharles/Requara/issues/336)
* **web:** code snippets show a JWT set to go in the query, and encode the query as the server does ([#176](https://github.com/anilcharles/Requara/issues/176)) ([4afc6bf](https://github.com/anilcharles/Requara/commit/4afc6bf95022fcacfedee063b9a8d6638d828558)), closes [#123](https://github.com/anilcharles/Requara/issues/123)
* **web:** code snippets show a query API key once, as the server sends it ([#124](https://github.com/anilcharles/Requara/issues/124)) ([3d39a62](https://github.com/anilcharles/Requara/commit/3d39a62109f55ca572f1d767b78bd0fec0774f93)), closes [#113](https://github.com/anilcharles/Requara/issues/113)
* **web:** code snippets show the query as written when Encode URL is off ([#188](https://github.com/anilcharles/Requara/issues/188)) ([2842c32](https://github.com/anilcharles/Requara/commit/2842c32bc99466b34c5fbbaa408080c2181ae316)), closes [#177](https://github.com/anilcharles/Requara/issues/177)
* **web:** code snippets show the URL's own query as it is sent ([#212](https://github.com/anilcharles/Requara/issues/212)) ([94edafc](https://github.com/anilcharles/Requara/commit/94edafc5d5979b83fad1863d6c65d464216a3432)), closes [#178](https://github.com/anilcharles/Requara/issues/178)
* **web:** colour the top-bar environment dot with the selected environment ([#442](https://github.com/anilcharles/Requara/issues/442)) ([9acbe9d](https://github.com/anilcharles/Requara/commit/9acbe9d4c45531220213938d2ebc50154afaddb6)), closes [#436](https://github.com/anilcharles/Requara/issues/436)
* **web:** Copy as cURL copies the Code dialog's cURL command ([#196](https://github.com/anilcharles/Requara/issues/196)) ([59b41cc](https://github.com/anilcharles/Requara/commit/59b41cc5d239b9aa93fcf068cfa3cd93cbb945e5)), closes [#192](https://github.com/anilcharles/Requara/issues/192)
* **web:** give off switches a visible border so they meet 3:1 contrast ([#365](https://github.com/anilcharles/Requara/issues/365)) ([89dbb89](https://github.com/anilcharles/Requara/commit/89dbb8990276a3b8363e85359316b53f2adae730))
* **web:** honour prefers-reduced-motion in the kit's animations ([#437](https://github.com/anilcharles/Requara/issues/437)) ([3327201](https://github.com/anilcharles/Requara/commit/3327201e8369f770e547c8d8414f17a742b1f014)), closes [#376](https://github.com/anilcharles/Requara/issues/376)
* **web:** join Params rows to the typed query the way the server does ([#239](https://github.com/anilcharles/Requara/issues/239)) ([5ddd58e](https://github.com/anilcharles/Requara/commit/5ddd58e87b19646e732b070c92340f342b659e4a)), closes [#181](https://github.com/anilcharles/Requara/issues/181)
* **web:** keep every body sub-tab visible next to the schema label ([#353](https://github.com/anilcharles/Requara/issues/353)) ([809f200](https://github.com/anilcharles/Requara/commit/809f200337bdc91eebb6918b71ee0bb8f803c319))
* **web:** long menus scroll and stay inside the window ([#101](https://github.com/anilcharles/Requara/issues/101)) ([5cefc40](https://github.com/anilcharles/Requara/commit/5cefc40439eeeb1842775789e766f2e52df3d223)), closes [#95](https://github.com/anilcharles/Requara/issues/95)
* **web:** open My workspace from /signin when the server is unreachable ([#449](https://github.com/anilcharles/Requara/issues/449)) ([2a7b626](https://github.com/anilcharles/Requara/commit/2a7b626b482df55887e24b56d0db72cf66a70994)), closes [#441](https://github.com/anilcharles/Requara/issues/441)
* **web:** show a query API key with an empty key in the code snippet ([#227](https://github.com/anilcharles/Requara/issues/227)) ([44554f9](https://github.com/anilcharles/Requara/commit/44554f91266f7bf2b1520f0f4aba5a4ff6399f15)), closes [#179](https://github.com/anilcharles/Requara/issues/179)
* **web:** show the elapsed time while a request is sending ([#447](https://github.com/anilcharles/Requara/issues/447)) ([f2131b7](https://github.com/anilcharles/Requara/commit/f2131b7bfe08d45e252ac8f44e90d21da2095301)), closes [#433](https://github.com/anilcharles/Requara/issues/433)
* **web:** show the Requara icon in the sidebar header instead of the R tile ([#302](https://github.com/anilcharles/Requara/issues/302)) ([fb3e038](https://github.com/anilcharles/Requara/commit/fb3e03857bcb4ff4758f72aa653519fba20cb66c)), closes [#300](https://github.com/anilcharles/Requara/issues/300)
* **web:** show the workspace name's descenders in the sidebar ([#254](https://github.com/anilcharles/Requara/issues/254)) ([f1dcba9](https://github.com/anilcharles/Requara/commit/f1dcba9ac84f8b79b3bbe53b78ea2ffdf85d4cb4)), closes [#246](https://github.com/anilcharles/Requara/issues/246)
* **web:** switch focus ring uses --rq-focus and stops moving under reduced motion ([#377](https://github.com/anilcharles/Requara/issues/377)) ([c169b0b](https://github.com/anilcharles/Requara/commit/c169b0b662aefadfe58f0d5d7ca35b9d3286599d)), closes [#366](https://github.com/anilcharles/Requara/issues/366)
* **web:** the API import dialog names the 10 MB limit for an oversized file in every browser ([#185](https://github.com/anilcharles/Requara/issues/185)) ([76568c3](https://github.com/anilcharles/Requara/commit/76568c37a0ef93e883c63d3f6bb0a50c3d0b27cf)), closes [#150](https://github.com/anilcharles/Requara/issues/150)
* **web:** turn off Monaco's sticky scroll so scrolled lines aren't drawn under pinned ones ([#326](https://github.com/anilcharles/Requara/issues/326)) ([0075875](https://github.com/anilcharles/Requara/commit/007587516a7a73c5d25b738a8b736aba5337233f)), closes [#325](https://github.com/anilcharles/Requara/issues/325)

## [0.1.5](https://github.com/anilcharles/Requara/compare/server-v0.1.4...server-v0.1.5) (2026-12-05)


### Bug Fixes

* **server:** give the server pod a writable /tmp so request scripts run on Kubernetes ([#85](https://github.com/anilcharles/Requara/issues/85)) ([f9e9d13](https://github.com/anilcharles/Requara/commit/f9e9d1346e1a7ff3f681b04f440b546eef115f64)), closes [#81](https://github.com/anilcharles/Requara/issues/81)
* **server:** send a query parameter once when the URL and Params both have it ([#60](https://github.com/anilcharles/Requara/issues/60)) ([417797c](https://github.com/anilcharles/Requara/commit/417797cbb45e20597784d3c90f99e472a0bc94fe))

## [0.1.4](https://github.com/anilcharles/Requara/compare/server-v0.1.3...server-v0.1.4) (2026-12-05)


### Bug Fixes

* **web:** keep "Not signed in" readable in the sidebar foot ([#50](https://github.com/anilcharles/Requara/issues/50)) ([8de8529](https://github.com/anilcharles/Requara/commit/8de8529fe3b5011365f3bd78726dc46f1fa8ccd5))

## [0.1.3](https://github.com/anilcharles/Requara/compare/server-v0.1.2...server-v0.1.3) (2026-12-05)


### Features

* **web:** request screen redesign to match the new design (light and dark) ([#43](https://github.com/anilcharles/Requara/issues/43)) ([df9aa88](https://github.com/anilcharles/Requara/commit/df9aa88cefd260633650df0c9050e78614b2286f))


### Bug Fixes

* **web:** match the request screen to the design exactly ([#45](https://github.com/anilcharles/Requara/issues/45)) ([5af4b46](https://github.com/anilcharles/Requara/commit/5af4b46cf5afd0d7a2951f0b02a8f0c51ba52b30))

## [0.1.2](https://github.com/anilcharles/requara/compare/server-v0.1.1...server-v0.1.2) (2026-11-27)


### Features

* **server:** Helm chart, installed into a kind cluster in CI and published with each release ([#35](https://github.com/anilcharles/requara/issues/35)) ([7762d33](https://github.com/anilcharles/requara/commit/7762d33a8ed80583268bbdf5a28c7cb5d2df922d))


### Bug Fixes

* **server:** publish the image as ghcr.io/anilcharles/requara, document it in the README ([#33](https://github.com/anilcharles/requara/issues/33)) ([d52c73a](https://github.com/anilcharles/requara/commit/d52c73a9dc136ca34ff9d59241267a51241c7fc1))

## [0.1.1](https://github.com/anilcharles/requara/compare/server-v0.1.0...server-v0.1.1) (2026-11-27)


### Features

* Postman parity features and a new web design without Ant Design ([#26](https://github.com/anilcharles/requara/issues/26)) ([b227868](https://github.com/anilcharles/requara/commit/b227868ca12e716888eb9ca29be8b03c0d356d2a))
* Speklo server, web UI and GPUI desktop app ([f7281dc](https://github.com/anilcharles/requara/commit/f7281dc72f8d832ed29fc857c036813a4b6610bf))
