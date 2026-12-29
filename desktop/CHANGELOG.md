# Changelog

## [0.8.1](https://github.com/anilcharles/Requara/compare/desktop-v0.8.0...desktop-v0.8.1) (2026-12-29)


### Bug Fixes

* **desktop:** check an Ask Requara key with Anthropic instead of always refusing it ([#1250](https://github.com/anilcharles/Requara/issues/1250)) ([1774a1a](https://github.com/anilcharles/Requara/commit/1774a1a24ae77d8b56f71b996bbaf1d83bf27fa2))

## [0.8.0](https://github.com/anilcharles/Requara/compare/desktop-v0.7.1...desktop-v0.8.0) (2026-12-26)


### Features

* **web,desktop,cli:** set up Codex as well as Claude Code over MCP ([#1235](https://github.com/anilcharles/Requara/issues/1235)) ([8ad8351](https://github.com/anilcharles/Requara/commit/8ad8351613bd7074f6e63f6d73874fe06e9ff9b5))

## [0.7.1](https://github.com/anilcharles/Requara/compare/desktop-v0.7.0...desktop-v0.7.1) (2026-12-25)


### Bug Fixes

* **desktop,web:** dock the Console inside the work panel ([#1222](https://github.com/anilcharles/Requara/issues/1222)) ([c50fbd8](https://github.com/anilcharles/Requara/commit/c50fbd844d3c3505fc2d3fec7833e39b38e7caf9))

## [0.7.0](https://github.com/anilcharles/Requara/compare/desktop-v0.6.0...desktop-v0.7.0) (2026-12-25)


### Features

* **desktop:** make new requests in a team workspace ([#1210](https://github.com/anilcharles/Requara/issues/1210)) ([5cff337](https://github.com/anilcharles/Requara/commit/5cff337086b3dc65f43a94ae08728c5c886c7dc7))
* **desktop:** rename and delete a team's collection ([#1213](https://github.com/anilcharles/Requara/issues/1213)) ([01006eb](https://github.com/anilcharles/Requara/commit/01006eb792275dbd1b8882085c941815f7620159)), closes [#1207](https://github.com/anilcharles/Requara/issues/1207)
* **web,desktop,server:** version history for environments and collection settings ([#1209](https://github.com/anilcharles/Requara/issues/1209)) ([cbd83a3](https://github.com/anilcharles/Requara/commit/cbd83a384163a657fb6b0539259143fd5499724b))


### Bug Fixes

* **desktop,web:** keep the keyboard in the dialog that is open ([#1214](https://github.com/anilcharles/Requara/issues/1214)) ([9ffa4cf](https://github.com/anilcharles/Requara/commit/9ffa4cfa98c2df9c95f5666d12dc64804f5446cc))
* **web,desktop,server,site:** publish text-only API changes, and close gaps in the features of 1.2.0 ([#1212](https://github.com/anilcharles/Requara/issues/1212)) ([b5c6c15](https://github.com/anilcharles/Requara/commit/b5c6c155ce8f1b5f994703689d5e0425073c249e))

## [0.6.0](https://github.com/anilcharles/Requara/compare/desktop-v0.5.0...desktop-v0.6.0) (2026-12-25)


### Features

* **desktop:** delete a team's saved request ([#1189](https://github.com/anilcharles/Requara/issues/1189)) ([bc93543](https://github.com/anilcharles/Requara/commit/bc9354315397f1427dac9ed29a87f2ff670339fe)), closes [#1183](https://github.com/anilcharles/Requara/issues/1183)
* **desktop:** export and import collections as files without signing in ([#1093](https://github.com/anilcharles/Requara/issues/1093)) ([4120a96](https://github.com/anilcharles/Requara/commit/4120a96948a05fdb6a2f44a606f44604904bfddc))
* **desktop:** WebSocket requests, as the web app has them ([#1133](https://github.com/anilcharles/Requara/issues/1133)) ([db2a6e1](https://github.com/anilcharles/Requara/commit/db2a6e14a674a3840767aad0f1581368ee1c001e)), closes [#1127](https://github.com/anilcharles/Requara/issues/1127)
* **server,desktop:** let Ask Requara search requests in large workspaces ([#1124](https://github.com/anilcharles/Requara/issues/1124)) ([30ceddb](https://github.com/anilcharles/Requara/commit/30ceddbb162a6c6b453b8d6f05e57ef36d41bccf)), closes [#1109](https://github.com/anilcharles/Requara/issues/1109)
* **server,helm:** choose where secrets are kept (OpenBao, Vault, Kubernetes, AWS, Azure, Google) ([#1146](https://github.com/anilcharles/Requara/issues/1146)) ([6fdd5c2](https://github.com/anilcharles/Requara/commit/6fdd5c22625bb4e418bb24e9789d5b8384b11e2c))
* **web,desktop,server:** import Bruno and Insomnia collections ([#1142](https://github.com/anilcharles/Requara/issues/1142)) ([eb81444](https://github.com/anilcharles/Requara/commit/eb814447ec17ce2ecb525ff0be325de33ee26e02))
* **web,desktop,server:** update an API from its OpenAPI file ([#1143](https://github.com/anilcharles/Requara/issues/1143)) ([5d882b8](https://github.com/anilcharles/Requara/commit/5d882b81f6a5e66d1d58a97b0c8030f3206002da))
* **web,desktop,server:** version history for saved requests ([#1144](https://github.com/anilcharles/Requara/issues/1144)) ([4b181d8](https://github.com/anilcharles/Requara/commit/4b181d8ae3830d5b58dc134b22fb9b4c300faa08))


### Bug Fixes

* **desktop,server:** keep request settings, files and WebSocket requests when moving and exporting ([#1122](https://github.com/anilcharles/Requara/issues/1122)) ([520dbed](https://github.com/anilcharles/Requara/commit/520dbedee4e218045420262d7ac754bd9651b3a2)), closes [#1102](https://github.com/anilcharles/Requara/issues/1102)
* **desktop,site,server,web:** close menus with Escape, taller editors, and a clearer audit log ([#1188](https://github.com/anilcharles/Requara/issues/1188)) ([0852652](https://github.com/anilcharles/Requara/commit/0852652c59e2b82991aeb1491b53b78497ba878c))
* **desktop:** keep values, statuses and API names readable in a narrow window ([#1125](https://github.com/anilcharles/Requara/issues/1125)) ([c26ebdc](https://github.com/anilcharles/Requara/commit/c26ebdc9b0721b7216692fde287d4b0d3ea3d3c9))
* **desktop:** show only what changed in the update dialog ([#1140](https://github.com/anilcharles/Requara/issues/1140)) ([cb59a8c](https://github.com/anilcharles/Requara/commit/cb59a8c7e566f4cc8f40243e8cde49482b3a592b))
* **server,desktop:** show every change in Ask Requara's preview and keep attached files private ([#1121](https://github.com/anilcharles/Requara/issues/1121)) ([054f239](https://github.com/anilcharles/Requara/commit/054f239534054f76e22e636a1641671dc2629733)), closes [#1103](https://github.com/anilcharles/Requara/issues/1103) [#1104](https://github.com/anilcharles/Requara/issues/1104)
* **server:** limit what a files .zip unpacks to and refuse all special-purpose addresses ([#1118](https://github.com/anilcharles/Requara/issues/1118)) ([efc1ebb](https://github.com/anilcharles/Requara/commit/efc1ebbdd9da54cc5aefa2192095101ab02ceb94)), closes [#1105](https://github.com/anilcharles/Requara/issues/1105) [#1108](https://github.com/anilcharles/Requara/issues/1108)
* **web:** don't name a Scratch folder over a WebSocket request in a collection ([#1145](https://github.com/anilcharles/Requara/issues/1145)) ([a73d5ea](https://github.com/anilcharles/Requara/commit/a73d5ea3bfa7aaf89ed62d6e88ff2ff1fe1531ea))

## [0.5.0](https://github.com/anilcharles/Requara/compare/desktop-v0.4.0...desktop-v0.5.0) (2026-12-24)


### Features

* **desktop:** Ask Requara, with your own providers on this computer ([#1089](https://github.com/anilcharles/Requara/issues/1089)) ([eb915ae](https://github.com/anilcharles/Requara/commit/eb915ae0aaa88dded0d0bf39b332cc399768d63b))

## [0.4.0](https://github.com/anilcharles/Requara/compare/desktop-v0.3.0...desktop-v0.4.0) (2026-12-24)


### Features

* **desktop:** proxy and client certificate in the request Settings, as on the web ([#1026](https://github.com/anilcharles/Requara/issues/1026)) ([4918d07](https://github.com/anilcharles/Requara/commit/4918d07873d32b6e73e9db45426ad446017373e9)), closes [#972](https://github.com/anilcharles/Requara/issues/972)


### Bug Fixes

* **desktop:** focused text fields use the web's text-colour border, not the accent ring ([#1050](https://github.com/anilcharles/Requara/issues/1050)) ([4069f56](https://github.com/anilcharles/Requara/commit/4069f567cdf8f1b50ae05daa5a12a9c2dfb4fb13)), closes [#1047](https://github.com/anilcharles/Requara/issues/1047)
* **desktop:** History table, filters and page subtitle match the web ([#1032](https://github.com/anilcharles/Requara/issues/1032)) ([c85b791](https://github.com/anilcharles/Requara/commit/c85b7916a2cfe650f505efd3f5e4a07768f1aa45))
* **desktop:** method colours, menu highlight, load errors and local examples match the web ([#1048](https://github.com/anilcharles/Requara/issues/1048)) ([20aa405](https://github.com/anilcharles/Requara/commit/20aa405fb4d97fc235b612213c2c8d29c4b1a295))
* **desktop:** mock server cards and Recent mock calls match the web ([#1037](https://github.com/anilcharles/Requara/issues/1037)) ([7287afa](https://github.com/anilcharles/Requara/commit/7287afa38d6cceee3a04955bcdac4440e6fd9bfd))
* **desktop:** mock server dialogs match the web ([#1035](https://github.com/anilcharles/Requara/issues/1035)) ([124960c](https://github.com/anilcharles/Requara/commit/124960c180f69170667638e2a03951ad355e6290))
* **desktop:** move a local collection while signed in, and keep the collection list current ([#1078](https://github.com/anilcharles/Requara/issues/1078)) ([f6fd016](https://github.com/anilcharles/Requara/commit/f6fd016af44b9c17678b63e00517ea61244a80f0)), closes [#1069](https://github.com/anilcharles/Requara/issues/1069)
* **desktop:** Postman imports keep their examples on this computer; sidebar couldn't-load matches the web ([#1053](https://github.com/anilcharles/Requara/issues/1053)) ([1e1403a](https://github.com/anilcharles/Requara/commit/1e1403a7be4dd0480e06d32d30157507a7047ac6)), closes [#1051](https://github.com/anilcharles/Requara/issues/1051)
* **desktop:** request screen matches the web: selected-tab ring, sending state, title-row menu ([#1015](https://github.com/anilcharles/Requara/issues/1015)) ([f35fb28](https://github.com/anilcharles/Requara/commit/f35fb2817b1c35880c1c4c700ccd1b2bea9123a3)), closes [#964](https://github.com/anilcharles/Requara/issues/964)
* **desktop:** text fields have the web's control-line edge and raise fill everywhere ([#1039](https://github.com/anilcharles/Requara/issues/1039)) ([264b8ad](https://github.com/anilcharles/Requara/commit/264b8ada459bffc72d59125fec1c35557d9b4e20))
* **desktop:** the signed-out collection menu keeps its hint inside the menu ([#1028](https://github.com/anilcharles/Requara/issues/1028)) ([108349e](https://github.com/anilcharles/Requara/commit/108349ec6ecfca3c65d09a067ba337ef3e1100fe)), closes [#995](https://github.com/anilcharles/Requara/issues/995)

## [0.3.0](https://github.com/anilcharles/Requara/compare/desktop-v0.2.0...desktop-v0.3.0) (2026-12-14)


### Features

* **desktop:** signed-out mock servers answer with the saved History response ([#951](https://github.com/anilcharles/Requara/issues/951)) ([4cbe7b8](https://github.com/anilcharles/Requara/commit/4cbe7b8dd7035899fc357b9c24445c4360d0a543))
* **desktop:** signed-out mock servers are created and run on this computer ([#941](https://github.com/anilcharles/Requara/issues/941)) ([b96d8ef](https://github.com/anilcharles/Requara/commit/b96d8ef76b2cb945e5412b5e687ee76a3192d2f9))
* **desktop:** signed-out Recent mock calls shows this computer's mock calls ([#946](https://github.com/anilcharles/Requara/issues/946)) ([d996bb1](https://github.com/anilcharles/Requara/commit/d996bb10f2891aeaaba91c78063dfa00a4da268e))
* **server:** Rust mock servers routes ([#954](https://github.com/anilcharles/Requara/issues/954)) ([b1922c4](https://github.com/anilcharles/Requara/commit/b1922c46616c10bf6de05e6fadfe9c302e5ba25e))


### Bug Fixes

* **desktop:** align the page card and page padding with the web ([#939](https://github.com/anilcharles/Requara/issues/939)) ([d9beac1](https://github.com/anilcharles/Requara/commit/d9beac19143dc6987e396dd8d37ceab07fd0f950))
* **desktop:** History table, selected-row ring and footer Sign in label match the web ([#959](https://github.com/anilcharles/Requara/issues/959)) ([33b6a46](https://github.com/anilcharles/Requara/commit/33b6a4673baa3ecfaf004fbb5a1aaab977d46c55))
* **desktop:** mock dialogs put close on the title row; no tooltip over an open dialog ([#943](https://github.com/anilcharles/Requara/issues/943)) ([0050ee1](https://github.com/anilcharles/Requara/commit/0050ee1628a09bffb8335e242dc9e87684c76f68))
* **desktop:** selected tree row ring is a 1px outside shadow, tree list one px up once, text and folders where the web puts them ([#965](https://github.com/anilcharles/Requara/issues/965)) ([#968](https://github.com/anilcharles/Requara/issues/968)) ([8281440](https://github.com/anilcharles/Requara/commit/828144084927ddbdc4d3136f255a8ff1bbbf8063))
* **desktop:** sidebar nav matches the web, signed-out footer and brand (part of [#345](https://github.com/anilcharles/Requara/issues/345)) ([#963](https://github.com/anilcharles/Requara/issues/963)) ([f46a695](https://github.com/anilcharles/Requara/commit/f46a695f0e1b3d4104aa1d4f33f4eb393e2ad1c7))
* **desktop:** signed-out footer, History subtitle and selected sidebar row match the web ([#955](https://github.com/anilcharles/Requara/issues/955)) ([16e70b3](https://github.com/anilcharles/Requara/commit/16e70b324277feed03be75c57e2a4a888903ec58))
* **desktop:** signed-out Mock servers shows the full page; History search has its icon ([#936](https://github.com/anilcharles/Requara/issues/936)) ([5dd5e77](https://github.com/anilcharles/Requara/commit/5dd5e771bf46dba17ae6769bc9e8dbcd93e1f0f6))
* **desktop:** Tab onto a cut-off request tab scrolls it into view ([#948](https://github.com/anilcharles/Requara/issues/948)) ([bb56cd1](https://github.com/anilcharles/Requara/commit/bb56cd16b9f6ccf002f8b3bd954bd6ed13d4aa00))
* restore [#955](https://github.com/anilcharles/Requara/issues/955)-[#957](https://github.com/anilcharles/Requara/issues/957) changes lost in the [#954](https://github.com/anilcharles/Requara/issues/954) merge ([#958](https://github.com/anilcharles/Requara/issues/958)) ([fb8931a](https://github.com/anilcharles/Requara/commit/fb8931a3c2ddc3401d4febf8c0e3f6f688b3d522))

## [0.2.0](https://github.com/anilcharles/Requara/compare/desktop-v0.1.8...desktop-v0.2.0) (2026-12-12)


### Features

* **desktop:** APIs header, Create an API and Import OpenAPI dialogs, and table states match the web ([#860](https://github.com/anilcharles/Requara/issues/860)) ([7eb64bb](https://github.com/anilcharles/Requara/commit/7eb64bb235f64fac9e61a9f13c49fc29bd5b897a))
* **desktop:** the APIs page works signed out and shows the web's empty table ([#866](https://github.com/anilcharles/Requara/issues/866)) ([7916798](https://github.com/anilcharles/Requara/commit/791679898680024b7df00c2e70e18eb4b8b73091))


### Bug Fixes

* **desktop:** Clear history follows the filtered History rows ([#879](https://github.com/anilcharles/Requara/issues/879)) ([#913](https://github.com/anilcharles/Requara/issues/913)) ([48d14e6](https://github.com/anilcharles/Requara/commit/48d14e6eeb8a8d33e7f1aed9a0beadd73ee0b229))
* **desktop:** History and request-screen leftovers ([#879](https://github.com/anilcharles/Requara/issues/879)) ([#888](https://github.com/anilcharles/Requara/issues/888)) ([7e84bf4](https://github.com/anilcharles/Requara/commit/7e84bf40b58c1507a110dc7b719ee2678ede00b5))
* **desktop:** History is a list, web is a table with a wrapping filter row ([#919](https://github.com/anilcharles/Requara/issues/919)) ([7b478b5](https://github.com/anilcharles/Requara/commit/7b478b5472b694b03018e16623f4851004a5fbaa))
* **desktop:** History panel traps focus and returns it to the opening row ([#891](https://github.com/anilcharles/Requara/issues/891)) ([f4daff8](https://github.com/anilcharles/Requara/commit/f4daff83080b7d2a1aea4714374654d2d6064abc))
* **desktop:** response meta row and status match the web ([#850](https://github.com/anilcharles/Requara/issues/850)) ([c2cca16](https://github.com/anilcharles/Requara/commit/c2cca1616ceb9e4b91e2a9d9b33a768b141fb034))
* **desktop:** response tab row fades at its cut edge instead of staying stale ([#911](https://github.com/anilcharles/Requara/issues/911)) ([#918](https://github.com/anilcharles/Requara/issues/918)) ([b074db7](https://github.com/anilcharles/Requara/commit/b074db7c505b594db175da4f6982812deb14b0fb))
* **desktop:** restore the response meta row from [#850](https://github.com/anilcharles/Requara/issues/850), lost in the [#859](https://github.com/anilcharles/Requara/issues/859) squash merge ([#902](https://github.com/anilcharles/Requara/issues/902)) ([d84c22f](https://github.com/anilcharles/Requara/commit/d84c22f902b3ff34f5784521d363e7b4d6079a80)), closes [#897](https://github.com/anilcharles/Requara/issues/897)
* **desktop:** share dialog avatars use the kit Avatar tokens, 28 px (Part of [#345](https://github.com/anilcharles/Requara/issues/345)) ([#869](https://github.com/anilcharles/Requara/issues/869)) ([d6e7498](https://github.com/anilcharles/Requara/commit/d6e749858732530214bb4ee4992a169c720d3403))
* **desktop:** Share dialog matches the web (one invite row, Invite off on an empty email, focus, avatars) ([#847](https://github.com/anilcharles/Requara/issues/847)) ([075967a](https://github.com/anilcharles/Requara/commit/075967a0e39288ce4b397e5953d129f994ef9238))
* **desktop:** sign-in buttons show the real provider logos, as the web does ([#840](https://github.com/anilcharles/Requara/issues/840)) ([0dded37](https://github.com/anilcharles/Requara/commit/0dded3773504717613b8b4c282357d71af4143fb))

## [0.1.8](https://github.com/anilcharles/Requara/compare/desktop-v0.1.7...desktop-v0.1.8) (2026-12-11)


### Features

* **desktop:** REQUARA_SHOT_SEND=&lt;url&gt; sends the open request to that URL in screenshot runs ([#778](https://github.com/anilcharles/Requara/issues/778)) ([b516dc7](https://github.com/anilcharles/Requara/commit/b516dc79b9abda1c7c71c89270b2c22b15b71f1a))


### Bug Fixes

* **desktop:** sign-in dialog opens on an empty address field, never on a remembered server ([#772](https://github.com/anilcharles/Requara/issues/772)) ([2c2e842](https://github.com/anilcharles/Requara/commit/2c2e842a12ec63cca21e833dc50904f97496769d))
* **desktop:** the console bar is a named button that reports open or closed; Escape clears the search first ([#776](https://github.com/anilcharles/Requara/issues/776)) ([a34e8fc](https://github.com/anilcharles/Requara/commit/a34e8fcc8a5a567642b3f52025c9298e8bbb7faf))
* **desktop:** the response status takes the spare room with no cap, and cuts with an ellipsis only when the tabs need it ([#780](https://github.com/anilcharles/Requara/issues/780)) ([4cb0edb](https://github.com/anilcharles/Requara/commit/4cb0edba6c22f649b6af750269fbdb0fee218705))

## [0.1.7](https://github.com/anilcharles/Requara/compare/desktop-v0.1.6...desktop-v0.1.7) (2026-12-11)


### Features

* **desktop:** APIs list matches the web, with Import OpenAPI ([#725](https://github.com/anilcharles/Requara/issues/725)) ([de3d959](https://github.com/anilcharles/Requara/commit/de3d9593dcb1a1a97a2298f6b7b225f52850620d))
* **desktop:** cancel a send in flight, as the web does ([#474](https://github.com/anilcharles/Requara/issues/474)) ([#761](https://github.com/anilcharles/Requara/issues/761)) ([c31540d](https://github.com/anilcharles/Requara/commit/c31540deb2dc3ca79f7e05762915d4fe0dec2b49))
* **desktop:** history matches the web: filters, wrap at 1024 px, menus, cell geometry ([#756](https://github.com/anilcharles/Requara/issues/756)) ([a8a3999](https://github.com/anilcharles/Requara/commit/a8a3999fca182a5ac7e5db4b78515acee7d3c8cc))
* **desktop:** MCP access in Settings matches the web: switch, key setup and the command ([#755](https://github.com/anilcharles/Requara/issues/755)) ([a5d518f](https://github.com/anilcharles/Requara/commit/a5d518f3ba682070ff3231c5fcaa477da8527147))
* **desktop:** mock servers ([#749](https://github.com/anilcharles/Requara/issues/749)) ([9b86348](https://github.com/anilcharles/Requara/commit/9b8634801a18b5d3e73158ed870f7cf67e08bc67))
* **desktop:** move a local collection to the organization ([#758](https://github.com/anilcharles/Requara/issues/758)) ([6ea40a3](https://github.com/anilcharles/Requara/commit/6ea40a3e27932163aa90f8c714442783a26ade99))
* **desktop:** request screen matches the web: Settings tab, scrolling tabs, timeout under 480 px, response meta, keyboard tabs ([#726](https://github.com/anilcharles/Requara/issues/726)) ([f566dd1](https://github.com/anilcharles/Requara/commit/f566dd13ef164b1eeb1ef92c24b7cd39a249e309))
* **desktop:** sign-in opens on the organization's sign-in options ([#750](https://github.com/anilcharles/Requara/issues/750)) ([6b45138](https://github.com/anilcharles/Requara/commit/6b45138ffd0ffcc6f30feb124a73785cd22fbfb9))


### Bug Fixes

* **desktop:** empty Environments card and layout fixes ([#757](https://github.com/anilcharles/Requara/issues/757)) ([4847ead](https://github.com/anilcharles/Requara/commit/4847ead9e01c4178421e3f0059f06f25f9ec7966))
* **desktop:** install by swapping the bundle in, not writing into it ([#751](https://github.com/anilcharles/Requara/issues/751)) ([ab3e847](https://github.com/anilcharles/Requara/commit/ab3e84734713c6bf8613b91a06a1b54a2e93b564))
* **desktop:** muted text takes the web's --rq-text-muted values ([#754](https://github.com/anilcharles/Requara/issues/754)) ([cfb3d64](https://github.com/anilcharles/Requara/commit/cfb3d643672bae99156a7ae61aea7a0a5a405b20))
* **desktop:** page titles match the web ([#753](https://github.com/anilcharles/Requara/issues/753)) ([ab8be2e](https://github.com/anilcharles/Requara/commit/ab8be2ed487df4cf8714e359500b448c2cfa1518))
* **desktop:** sign-in provider buttons centre their mark and label, as the web does ([#760](https://github.com/anilcharles/Requara/issues/760)) ([1b990ae](https://github.com/anilcharles/Requara/commit/1b990ae8a5fbf9c2522a04267defafaf08b0dc0a))
* **desktop:** the script-error notice sits 12 px above the body, as on the web ([#759](https://github.com/anilcharles/Requara/issues/759)) ([5fffc79](https://github.com/anilcharles/Requara/commit/5fffc79c5223b506ae27c89ad06d8a488137a297))

## [0.1.6](https://github.com/anilcharles/Requara/compare/desktop-v0.1.6-beta.4...desktop-v0.1.6) (2026-12-10)


### Bug Fixes

* **desktop:** Cancel a send closes the HTTP connection ([#720](https://github.com/anilcharles/Requara/issues/720)) ([effd7be](https://github.com/anilcharles/Requara/commit/effd7beee58ea06dab3acb58ad0364698d6fa499))

## [0.1.6-beta.4](https://github.com/anilcharles/Requara/compare/desktop-v0.1.6-beta.3...desktop-v0.1.6-beta.4) (2026-12-10)


### Features

* **desktop:** console layout and controls match the web ([#617](https://github.com/anilcharles/Requara/issues/617)) ([511f68a](https://github.com/anilcharles/Requara/commit/511f68aeb21463359780af8c5878b8c3a119f056))


### Bug Fixes

* **brand:** the logo dot is the accent blue [#3](https://github.com/anilcharles/Requara/issues/3)D8BFF, not indigo ([#713](https://github.com/anilcharles/Requara/issues/713)) ([82118a7](https://github.com/anilcharles/Requara/commit/82118a75c90b3762ca8508173b5b916bde7b61ff))
* **desktop:** a cURL import keeps a {{variable}} URL as written ([#686](https://github.com/anilcharles/Requara/issues/686)) ([8ae2417](https://github.com/anilcharles/Requara/commit/8ae24170d371db303ba74fbef3f9db1b57d6d20c)), closes [#570](https://github.com/anilcharles/Requara/issues/570)
* **desktop:** accent_soft is the web's translucent accent tint ([#654](https://github.com/anilcharles/Requara/issues/654)) ([7538da2](https://github.com/anilcharles/Requara/commit/7538da226098c641b1917b2ed9f15f00a0203a96)), closes [#490](https://github.com/anilcharles/Requara/issues/490)
* **desktop:** APIs list and design page layout no longer cut or touch text ([#485](https://github.com/anilcharles/Requara/issues/485)) ([#716](https://github.com/anilcharles/Requara/issues/716)) ([ba68b75](https://github.com/anilcharles/Requara/commit/ba68b75bb19ebff3dfedcf90b71d2e415dd7f627))
* **desktop:** APIs list status text matches the web ([#655](https://github.com/anilcharles/Requara/issues/655)) ([c221122](https://github.com/anilcharles/Requara/commit/c2211223f9367358ad54b40a7fe3ea65be010298)), closes [#483](https://github.com/anilcharles/Requara/issues/483)
* **desktop:** changed-item glyph and 'required' label use design tokens ([#639](https://github.com/anilcharles/Requara/issues/639)) ([52bcf13](https://github.com/anilcharles/Requara/commit/52bcf133dadc82b9aa367ad5728e2752570e167e)), closes [#504](https://github.com/anilcharles/Requara/issues/504)
* **desktop:** console error badge uses the accent like the web (Closes [#516](https://github.com/anilcharles/Requara/issues/516)) ([#614](https://github.com/anilcharles/Requara/issues/614)) ([9a56183](https://github.com/anilcharles/Requara/commit/9a5618346e640c3db51c8a7cb8cc87915acb088e))
* **desktop:** Discard on the unsaved-changes strip has a readable label ([#669](https://github.com/anilcharles/Requara/issues/669)) ([963db77](https://github.com/anilcharles/Requara/commit/963db777472dbc81e830ee2e2c05449b93640554)), closes [#626](https://github.com/anilcharles/Requara/issues/626)
* **desktop:** docs code panel follows the theme with tokens, not fixed greys ([#518](https://github.com/anilcharles/Requara/issues/518)) ([#695](https://github.com/anilcharles/Requara/issues/695)) ([6968347](https://github.com/anilcharles/Requara/commit/6968347b4dc4ae603169e2028ac546c0b4f74243))
* **desktop:** Duplicate on a request copies its unsaved edits ([#632](https://github.com/anilcharles/Requara/issues/632)) ([6f4f578](https://github.com/anilcharles/Requara/commit/6f4f578c5e1d9880542ad7537cfbcb6427984f11)), closes [#583](https://github.com/anilcharles/Requara/issues/583)
* **desktop:** every row of the workspace switcher takes the keyboard ([#681](https://github.com/anilcharles/Requara/issues/681)) ([e700c7a](https://github.com/anilcharles/Requara/commit/e700c7a884ca0c0f1dfc338bb3b325c2d484ad6b)), closes [#611](https://github.com/anilcharles/Requara/issues/611)
* **desktop:** name the local workspace "This computer" ([#612](https://github.com/anilcharles/Requara/issues/612)) ([554051d](https://github.com/anilcharles/Requara/commit/554051db572d4446fcd4c35499062c78f7c91937))
* **desktop:** primary buttons use weight 600 like the web ([#651](https://github.com/anilcharles/Requara/issues/651)) ([7b0158a](https://github.com/anilcharles/Requara/commit/7b0158a61bfe0c4f92eb12bbe594f6e1d4681263)), closes [#492](https://github.com/anilcharles/Requara/issues/492)
* **desktop:** selected docs tab and field type labels use the text accent ([#486](https://github.com/anilcharles/Requara/issues/486)) ([#685](https://github.com/anilcharles/Requara/issues/685)) ([bd0d2f7](https://github.com/anilcharles/Requara/commit/bd0d2f77c80b749b1e3a2242d327886bab6ef982))
* **desktop:** sign the macOS app ad hoc before the dmg is made ([#637](https://github.com/anilcharles/Requara/issues/637)) ([762a573](https://github.com/anilcharles/Requara/commit/762a5736873321767f6dc68cc1d6ae6de4f201ae)), closes [#536](https://github.com/anilcharles/Requara/issues/536)
* **desktop:** signed-out secret variables match the server when left empty ([#647](https://github.com/anilcharles/Requara/issues/647)) ([ff23ef6](https://github.com/anilcharles/Requara/commit/ff23ef69ee8a8e97858ec5221f07ffc6269463ec)), closes [#581](https://github.com/anilcharles/Requara/issues/581)
* **desktop:** style-guide tag names errors and warnings separately ([#517](https://github.com/anilcharles/Requara/issues/517)) ([#683](https://github.com/anilcharles/Requara/issues/683)) ([d0645bf](https://github.com/anilcharles/Requara/commit/d0645bf3cfef253e2176ba5b8699c2da3f834397))
* **desktop:** the import summary says which folders were flattened ([#687](https://github.com/anilcharles/Requara/issues/687)) ([4e239d7](https://github.com/anilcharles/Requara/commit/4e239d7681f6a546cf708b926490bf525d17c63d)), closes [#564](https://github.com/anilcharles/Requara/issues/564)
* **desktop:** the red close button asks about unsaved edits, as Cmd+Q does ([#641](https://github.com/anilcharles/Requara/issues/641)) ([c2f807b](https://github.com/anilcharles/Requara/commit/c2f807be5118a27600969db470c6bb1ffe12ae93)), closes [#568](https://github.com/anilcharles/Requara/issues/568)
* **web:** name the code font JetBrains Mono and list it once ([#646](https://github.com/anilcharles/Requara/issues/646)) ([12aa66f](https://github.com/anilcharles/Requara/commit/12aa66f0ff020f809fa8f7272e221471dc233a69))

## [0.1.6-beta.3](https://github.com/anilcharles/Requara/compare/desktop-v0.1.6-beta.2...desktop-v0.1.6-beta.3) (2026-12-09)


### Bug Fixes

* **desktop:** a beta copy offers newer betas ([#602](https://github.com/anilcharles/Requara/issues/602)) ([6f4935a](https://github.com/anilcharles/Requara/commit/6f4935a368a617d651d7d7249cd7a10ff656bfd6)), closes [#599](https://github.com/anilcharles/Requara/issues/599)
* **desktop:** re-sign updates only with this team's identity, with a timeout ([#606](https://github.com/anilcharles/Requara/issues/606)) ([082e7b7](https://github.com/anilcharles/Requara/commit/082e7b7eb264ca74f236578e4ad6714d39a91712))
* **desktop:** update pill stays inside the sidebar at every zoom ([#604](https://github.com/anilcharles/Requara/issues/604)) ([4d4df03](https://github.com/anilcharles/Requara/commit/4d4df03adae4196d433600bbae29f3eab548e482))

## [0.1.6-beta.2](https://github.com/anilcharles/Requara/compare/desktop-v0.1.6-beta.1...desktop-v0.1.6-beta.2) (2026-12-09)


### Features

* **desktop:** full local workspace without sign-in ([#542](https://github.com/anilcharles/Requara/issues/542)) ([e139130](https://github.com/anilcharles/Requara/commit/e1391307e9a307ced0386548c3242f25abfd4656))


### Bug Fixes

* **desktop:** disabled primary buttons no longer panic in debug builds ([#592](https://github.com/anilcharles/Requara/issues/592)) ([09d8898](https://github.com/anilcharles/Requara/commit/09d8898162be9cd19978d54f7fd9c8b43e0b741a))
* **desktop:** fit the Monitors table to its pane, like the web ([#477](https://github.com/anilcharles/Requara/issues/477)) ([4e81f52](https://github.com/anilcharles/Requara/commit/4e81f525cf43800685dcd2d7442683be33392fd2))
* **desktop:** free the return and instance locks at once when let go ([#488](https://github.com/anilcharles/Requara/issues/488)) ([923707f](https://github.com/anilcharles/Requara/commit/923707f1a836f26e08107b2ee7d3d7d84cd5963a)), closes [#452](https://github.com/anilcharles/Requara/issues/452)
* **desktop:** give off switches a visible border, matching the web ([#384](https://github.com/anilcharles/Requara/issues/384)) ([2886461](https://github.com/anilcharles/Requara/commit/288646139f0adb48873a25768e96fce632a37b1c))
* **desktop:** only owners can send an invite ([#495](https://github.com/anilcharles/Requara/issues/495)) ([2a36e7c](https://github.com/anilcharles/Requara/commit/2a36e7c06433cbfcf6b73de9a6fe02203238b4eb))
* **desktop:** replace leftover Ant Design palette colours with the design tokens ([#481](https://github.com/anilcharles/Requara/issues/481)) ([df4a7c2](https://github.com/anilcharles/Requara/commit/df4a7c27b1565368575cf2a2edd4c5111380c0e8)), closes [#429](https://github.com/anilcharles/Requara/issues/429)
* **desktop:** replace the remaining Ant Design greens, reds and grey with the design tokens ([#514](https://github.com/anilcharles/Requara/issues/514)) ([c883cef](https://github.com/anilcharles/Requara/commit/c883cefd38398fe7fe6f0a724613ae245616e13d)), closes [#480](https://github.com/anilcharles/Requara/issues/480)
* **desktop:** save local edits on quit, move and duplicate requests, keep screenshot runs out of the real data folder ([#586](https://github.com/anilcharles/Requara/issues/586)) ([e95e39b](https://github.com/anilcharles/Requara/commit/e95e39b65754648e3886c4f2ec5690e04c4c2dc6))
* **desktop:** show status as a dot, 14% console tints, 100% zoom for screenshots ([#530](https://github.com/anilcharles/Requara/issues/530)) ([1ee1b84](https://github.com/anilcharles/Requara/commit/1ee1b84c86950beadcf91f69986bc7087f48e519))
* **desktop:** signed-out local workspace: secret variables, masked History, import and export ([#584](https://github.com/anilcharles/Requara/issues/584)) ([ffcc7e7](https://github.com/anilcharles/Requara/commit/ffcc7e76e582283c97ba6b7c1cb2984cdecba621))
* **desktop:** white labels on accent buttons, faded disabled primaries as on the web ([#494](https://github.com/anilcharles/Requara/issues/494)) ([3c30fbe](https://github.com/anilcharles/Requara/commit/3c30fbe94a07f23454da40a420ef44d78eba04f9))

## [0.1.6-beta.1](https://github.com/anilcharles/Requara/compare/desktop-v0.1.5...desktop-v0.1.6-beta.1) (2026-12-07)


### Features

* **desktop:** add "New team workspace…" to the workspace menu ([#279](https://github.com/anilcharles/Requara/issues/279)) ([a7df809](https://github.com/anilcharles/Requara/commit/a7df8092de8931f790473ee37b8e01f256a0e1fd)), closes [#154](https://github.com/anilcharles/Requara/issues/154)
* **desktop:** AWS Signature and Digest auth in the Auth tab ([#305](https://github.com/anilcharles/Requara/issues/305)) ([27ee9f3](https://github.com/anilcharles/Requara/commit/27ee9f369fe042f7a926dea01c4e95f2e77663cd)), closes [#291](https://github.com/anilcharles/Requara/issues/291)
* **desktop:** back up local data before the first beta, and Return to stable now ([#401](https://github.com/anilcharles/Requara/issues/401)) ([ee85896](https://github.com/anilcharles/Requara/commit/ee858966958aa16d06c85c0ad20fbbb75a1ae9f4))
* **desktop:** Beta updates switch in a new Settings window ([#367](https://github.com/anilcharles/Requara/issues/367)) ([0ebe213](https://github.com/anilcharles/Requara/commit/0ebe2130329cf2ab05d9aded99a6de85c81a9e4e))
* **desktop:** import Postman collections and cURL, and export collections, like the web ([#283](https://github.com/anilcharles/Requara/issues/283)) ([d13096a](https://github.com/anilcharles/Requara/commit/d13096a936b4b3e346e6f58418634e7edc55a529)), closes [#77](https://github.com/anilcharles/Requara/issues/77)
* **desktop:** OAuth 2.0 and JWT bearer auth as the web has them ([#290](https://github.com/anilcharles/Requara/issues/290)) ([8b1d1af](https://github.com/anilcharles/Requara/commit/8b1d1af90f21a447cd52eaf394234f7ca86ca019))
* **desktop:** show the Requara icon in the sidebar header, as the web does ([#311](https://github.com/anilcharles/Requara/issues/311)) ([8a32790](https://github.com/anilcharles/Requara/commit/8a3279056702005ee69d020933ce9a0fe9e24f22)), closes [#301](https://github.com/anilcharles/Requara/issues/301)
* **desktop:** show when an update is available, with notes, and install it ([#122](https://github.com/anilcharles/Requara/issues/122)) ([c538e60](https://github.com/anilcharles/Requara/commit/c538e60f8312c9e40ffed914f7abc6ce604c57cf))


### Bug Fixes

* **desktop:** "Inherit from collection" and the {{token}} placeholder, as on the web ([#335](https://github.com/anilcharles/Requara/issues/335)) ([a8bc303](https://github.com/anilcharles/Requara/commit/a8bc303306a67d90a2e9976683b6ca8ba077f9bb)), closes [#317](https://github.com/anilcharles/Requara/issues/317)
* **desktop:** a local send whose address holds a variable gives a clear error ([#174](https://github.com/anilcharles/Requara/issues/174)) ([58c8f37](https://github.com/anilcharles/Requara/commit/58c8f379c611c1d910ccd7710c70b4a2ab46bad4))
* **desktop:** a query API key replaces a parameter with the same key ([#116](https://github.com/anilcharles/Requara/issues/116)) ([f20add4](https://github.com/anilcharles/Requara/commit/f20add4ca2960d05979565740277e843c053f317)), closes [#63](https://github.com/anilcharles/Requara/issues/63)
* **desktop:** add https:// to a schemeless URL whose query contains :// ([#218](https://github.com/anilcharles/Requara/issues/218)) ([61c6084](https://github.com/anilcharles/Requara/commit/61c60848cbadc2324765b29c54552227c748fb90)), closes [#175](https://github.com/anilcharles/Requara/issues/175)
* **desktop:** build the code snippets' query the way the request is sent ([#209](https://github.com/anilcharles/Requara/issues/209)) ([725addc](https://github.com/anilcharles/Requara/commit/725addcd29a018fbc544ce66a567c1e20bee2f1e)), closes [#112](https://github.com/anilcharles/Requara/issues/112)
* **desktop:** bump serde_json for RUSTSEC-2026-0650 ([#380](https://github.com/anilcharles/Requara/issues/380)) ([bcb189c](https://github.com/anilcharles/Requara/commit/bcb189c79c400740b55d6bb0cc567427d6bda513))
* **desktop:** clearing the request timeout saves the same document every time ([#140](https://github.com/anilcharles/Requara/issues/140)) ([ab946fd](https://github.com/anilcharles/Requara/commit/ab946fd067e99fe0363fb7f55eb1d336366fdc77)), closes [#80](https://github.com/anilcharles/Requara/issues/80)
* **desktop:** Copy as cURL includes the request's auth ([#159](https://github.com/anilcharles/Requara/issues/159)) ([fcd7ec7](https://github.com/anilcharles/Requara/commit/fcd7ec73d5ecaea7cfe1a7088b3716d39767ee9e)), closes [#114](https://github.com/anilcharles/Requara/issues/114)
* **desktop:** Copy as cURL keeps {{variables}} readable in the query ([#195](https://github.com/anilcharles/Requara/issues/195)) ([106bc25](https://github.com/anilcharles/Requara/commit/106bc257a9d6129daceb94b67bea175dc6103790)), closes [#115](https://github.com/anilcharles/Requara/issues/115)
* **desktop:** default to http:// for local hosts in scheme-less URLs ([#252](https://github.com/anilcharles/Requara/issues/252)) ([620ff02](https://github.com/anilcharles/Requara/commit/620ff022c3f7a5e64951ab9938c49eb6319d8155)), closes [#250](https://github.com/anilcharles/Requara/issues/250)
* **desktop:** escape single quotes in Copy as cURL ([#229](https://github.com/anilcharles/Requara/issues/229)) ([aa63d5c](https://github.com/anilcharles/Requara/commit/aa63d5c6fe98e2e384775cdde2366c8c0b184540)), closes [#127](https://github.com/anilcharles/Requara/issues/127)
* **desktop:** give new environments the accent [#3](https://github.com/anilcharles/Requara/issues/3)D8BFF, like the web ([#428](https://github.com/anilcharles/Requara/issues/428)) ([4c45d38](https://github.com/anilcharles/Requara/commit/4c45d3800e68f530acc94fe4f2de620c1bc05a4f)), closes [#414](https://github.com/anilcharles/Requara/issues/414)
* **desktop:** give the sign-in listener one deadline for the whole request line ([#216](https://github.com/anilcharles/Requara/issues/216)) ([99a0954](https://github.com/anilcharles/Requara/commit/99a095425ca85d4aad4ad24b355e9aa6b6368882)), closes [#135](https://github.com/anilcharles/Requara/issues/135)
* **desktop:** honour Encode URL when sending locally, and send the same query as the server ([#130](https://github.com/anilcharles/Requara/issues/130)) ([89cfaca](https://github.com/anilcharles/Requara/commit/89cfaca9d700531f3d459bc8602c88659f62b69f))
* **desktop:** install-local.sh takes the app version from Cargo.toml ([#158](https://github.com/anilcharles/Requara/issues/158)) ([479cc81](https://github.com/anilcharles/Requara/commit/479cc81c331fcffd9669d8f2634b40cc15bf46e9)), closes [#134](https://github.com/anilcharles/Requara/issues/134)
* **desktop:** keep a {{ variable }} with spaces readable in the typed query ([#339](https://github.com/anilcharles/Requara/issues/339)) ([df94d14](https://github.com/anilcharles/Requara/commit/df94d14f9cdf3f0817d1c1462835c9404900036a)), closes [#213](https://github.com/anilcharles/Requara/issues/213)
* **desktop:** keep every dialog's buttons inside its box ([#285](https://github.com/anilcharles/Requara/issues/285)) ([1decb2a](https://github.com/anilcharles/Requara/commit/1decb2aab2672f6f9138bcef5d1b07afffbc7271)), closes [#271](https://github.com/anilcharles/Requara/issues/271)
* **desktop:** keep the UI zoom and theme per test thread ([#332](https://github.com/anilcharles/Requara/issues/332)) ([5bc2d22](https://github.com/anilcharles/Requara/commit/5bc2d22fb5dac4fad8d93843abd9692b43c8cb74)), closes [#318](https://github.com/anilcharles/Requara/issues/318)
* **desktop:** let the request tabs row scroll and give the editor pane its full width ([#240](https://github.com/anilcharles/Requara/issues/240)) ([eb67dec](https://github.com/anilcharles/Requara/commit/eb67deca2362973ea780f81357b8767c66547447)), closes [#225](https://github.com/anilcharles/Requara/issues/225)
* **desktop:** mask auth secrets echoed back to a local send ([#417](https://github.com/anilcharles/Requara/issues/417)) ([ac7e175](https://github.com/anilcharles/Requara/commit/ac7e1759fc742713f0c43748243aad2d13cb65f4)), closes [#406](https://github.com/anilcharles/Requara/issues/406)
* **desktop:** match the web's Auth inherit label and Digest placeholders ([#314](https://github.com/anilcharles/Requara/issues/314)) ([2de1068](https://github.com/anilcharles/Requara/commit/2de106871596ea6b34e4eaaddbbd870b89f9bebf)), closes [#310](https://github.com/anilcharles/Requara/issues/310)
* **desktop:** name the demo Fieldline Logistics like the server ([#333](https://github.com/anilcharles/Requara/issues/333)) ([8bc2673](https://github.com/anilcharles/Requara/commit/8bc2673de7d8fdbe92c5e6763c127e6ac7926969)), closes [#328](https://github.com/anilcharles/Requara/issues/328)
* **desktop:** only turn the keychain off for REQUARA_SHOT in screenshot builds ([#242](https://github.com/anilcharles/Requara/issues/242)) ([ffe2bd5](https://github.com/anilcharles/Requara/commit/ffe2bd507fe9ea418e7ef71a6abac0b6aae2369e)), closes [#171](https://github.com/anilcharles/Requara/issues/171)
* **desktop:** open dropdowns 6px below their trigger, as the web does ([#220](https://github.com/anilcharles/Requara/issues/220)) ([f1977a0](https://github.com/anilcharles/Requara/commit/f1977a0cd3fa3c926084ec0200ba17c91ecc316e))
* **desktop:** parse and compare pre-release versions like 0.1.6-beta.1 ([#330](https://github.com/anilcharles/Requara/issues/330)) ([77a2646](https://github.com/anilcharles/Requara/commit/77a2646936cfac61712783583032952b05051099)), closes [#323](https://github.com/anilcharles/Requara/issues/323)
* **desktop:** save environment variables with PATCH so edits by others aren't lost ([#430](https://github.com/anilcharles/Requara/issues/430)) ([738192d](https://github.com/anilcharles/Requara/commit/738192d1daf9cc5bdd233109adc5e3e92a5689d1))
* **desktop:** screenshot mode shows the lower Auth fields, the grant menu and Auth on reference data ([#337](https://github.com/anilcharles/Requara/issues/337)) ([37aa631](https://github.com/anilcharles/Requara/commit/37aa631e240bbd789f4f660e15216f530c05fbba)), closes [#303](https://github.com/anilcharles/Requara/issues/303)
* **desktop:** scrolling menus show the web's thin scrollbar ([#201](https://github.com/anilcharles/Requara/issues/201)) ([b8165d3](https://github.com/anilcharles/Requara/commit/b8165d32f36f4c0fe76305241aab224784958c3c)), closes [#152](https://github.com/anilcharles/Requara/issues/152)
* **desktop:** scrolling panes show a scrollbar, like the web ([#234](https://github.com/anilcharles/Requara/issues/234)) ([bb48145](https://github.com/anilcharles/Requara/commit/bb4814514d56a746b575bf0e074b467abaae8862))
* **desktop:** serialize and retry hdiutil in the disk image tests ([#286](https://github.com/anilcharles/Requara/issues/286)) ([b2c587e](https://github.com/anilcharles/Requara/commit/b2c587e0bd0e1cfbb90711d43fb74c032e933685)), closes [#284](https://github.com/anilcharles/Requara/issues/284)
* **desktop:** show a refused workspace create as an error toast, as the web does ([#289](https://github.com/anilcharles/Requara/issues/289)) ([b3e141d](https://github.com/anilcharles/Requara/commit/b3e141d4abd1230e7c75df6e8cbf56bba7e6c3ea)), closes [#272](https://github.com/anilcharles/Requara/issues/272)
* **desktop:** show OAuth grant types as a select when the Auth pane is too narrow for one row ([#299](https://github.com/anilcharles/Requara/issues/299)) ([daf88d6](https://github.com/anilcharles/Requara/commit/daf88d6fa476177eb4a74f353c189dcd822288b6)), closes [#296](https://github.com/anilcharles/Requara/issues/296)
* **desktop:** stop the sign-in listener resetting its own answer ([#236](https://github.com/anilcharles/Requara/issues/236)) ([ff73055](https://github.com/anilcharles/Requara/commit/ff730559da6ddc0660e3b236f3450338d6ed99ba)), closes [#170](https://github.com/anilcharles/Requara/issues/170)
* **desktop:** the collections tree shows an open tab's unsaved method ([#343](https://github.com/anilcharles/Requara/issues/343)) ([3f285fd](https://github.com/anilcharles/Requara/commit/3f285fd23237e0f0dd15bd231e3114874dec378e)), closes [#340](https://github.com/anilcharles/Requara/issues/340)
* **desktop:** the workspace menu opens below its button and scrolls when long ([#151](https://github.com/anilcharles/Requara/issues/151)) ([d5e8572](https://github.com/anilcharles/Requara/commit/d5e857266930c142db69538af3acfb674230ea8a)), closes [#96](https://github.com/anilcharles/Requara/issues/96)
* **desktop:** tighten the sign-in callback and encode the provider id ([#136](https://github.com/anilcharles/Requara/issues/136)) ([6b99cdb](https://github.com/anilcharles/Requara/commit/6b99cdb9ce608378e3e80806b2a69964e2ad7fb2))
* **desktop:** update dialog leftovers: ⌘ line width, notes scroll position, and the review follow-ups ([#187](https://github.com/anilcharles/Requara/issues/187)) ([2b818f6](https://github.com/anilcharles/Requara/commit/2b818f6bbb4fd4ac406c26b1cfe570df6472dd4c))
* **desktop:** update test no longer builds a disk image for the codesign cases; failed commands say why ([#221](https://github.com/anilcharles/Requara/issues/221)) ([77901e7](https://github.com/anilcharles/Requara/commit/77901e71bd9bc62a4461f6e21923133134051da9))
* **desktop:** with Encode URL off send the path as typed, and match the server on rows already in the URL ([#217](https://github.com/anilcharles/Requara/issues/217)) ([ffe8a9e](https://github.com/anilcharles/Requara/commit/ffe8a9eef2a2186b9c0bdc5a42cc8b4d76ecc08a)), closes [#129](https://github.com/anilcharles/Requara/issues/129)
* leave the Authorization header out when the bearer token is empty ([#277](https://github.com/anilcharles/Requara/issues/277)) ([f99661d](https://github.com/anilcharles/Requara/commit/f99661d5be2d4e029a8c9c7ffb9c1c48d4f2f8a6))

## [0.1.5](https://github.com/anilcharles/Requara/compare/desktop-v0.1.4...desktop-v0.1.5) (2026-12-05)


### Bug Fixes

* **desktop:** send a query param once when the URL already carries it ([#59](https://github.com/anilcharles/Requara/issues/59)) ([70d84a3](https://github.com/anilcharles/Requara/commit/70d84a3df423e99f33e86487f5c6092adb559751)), closes [#58](https://github.com/anilcharles/Requara/issues/58) [#57](https://github.com/anilcharles/Requara/issues/57)

## [0.1.4](https://github.com/anilcharles/Requara/compare/desktop-v0.1.3...desktop-v0.1.4) (2026-12-05)


### Bug Fixes

* **desktop:** match the Environments page to the web app ([#52](https://github.com/anilcharles/Requara/issues/52)) ([51f3da1](https://github.com/anilcharles/Requara/commit/51f3da1615ca6eade703e0cd39f3827b25df7f14))

## [0.1.3](https://github.com/anilcharles/Requara/compare/desktop-v0.1.2...desktop-v0.1.3) (2026-12-05)


### Features

* **desktop:** match the web app's design and features ([#40](https://github.com/anilcharles/Requara/issues/40)) ([14ca22a](https://github.com/anilcharles/Requara/commit/14ca22ad7e126f964c8e18e9d2c31d12feee2535))
* **desktop:** request screen redesign to match the new design (light and dark) ([#44](https://github.com/anilcharles/Requara/issues/44)) ([7c6c351](https://github.com/anilcharles/Requara/commit/7c6c35181aac6983e7129d03272f5dfdf7fb4da2))

## [0.1.2](https://github.com/anilcharles/requara/compare/desktop-v0.1.1...desktop-v0.1.2) (2026-11-27)


### Bug Fixes

* **desktop:** declare the Linux packages' runtime dependencies ([#32](https://github.com/anilcharles/requara/issues/32)) ([668892b](https://github.com/anilcharles/requara/commit/668892b2094430c9cbac57f06466ec9e77f33ca0))

## [0.1.1](https://github.com/anilcharles/requara/compare/desktop-v0.1.0...desktop-v0.1.1) (2026-11-27)


### Features

* Postman parity features and a new web design without Ant Design ([#26](https://github.com/anilcharles/requara/issues/26)) ([b227868](https://github.com/anilcharles/requara/commit/b227868ca12e716888eb9ca29be8b03c0d356d2a))
* Speklo server, web UI and GPUI desktop app ([f7281dc](https://github.com/anilcharles/requara/commit/f7281dc72f8d832ed29fc857c036813a4b6610bf))
