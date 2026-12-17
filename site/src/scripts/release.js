/* Newest published desktop-v* release that already has every main installer. A release is
   published minutes before its files are uploaded, one platform at a time; until the last
   one is there, the release before it is offered, so no platform loses its download. */
const RELEASE_NEEDS=[/_aarch64\.dmg$/,/_x64\.dmg$/,/-setup\.exe$/i,/\.AppImage$/,/_amd64\.deb$/];
function pickRelease(list,beta){
  return list.filter(x=>!x.draft&&!!x.prerelease===beta&&/^desktop-v/.test(x.tag_name)&&RELEASE_NEEDS.every(re=>(x.assets||[]).some(a=>re.test(a.name))))
    .sort((a,b)=>new Date(b.published_at)-new Date(a.published_at))[0]||null;
}
/* Newest stable server-v* release whose self-host bundle is uploaded. */
function pickServer(list){
  return list.filter(x=>!x.draft&&!x.prerelease&&/^server-v/.test(x.tag_name)&&(x.assets||[]).some(a=>/^requara-selfhost-.+\.tar\.gz$/.test(a.name)))
    .sort((a,b)=>new Date(b.published_at)-new Date(a.published_at))[0]||null;
}
