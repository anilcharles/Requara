/* Newest published desktop-v* release that already has an installer. A release is published
   minutes before its files are uploaded; until then the one before it is offered. */
function pickRelease(list,beta){
  return list.filter(x=>!x.draft&&!!x.prerelease===beta&&/^desktop-v/.test(x.tag_name)&&(x.assets||[]).some(a=>/\.(dmg|exe|msi|AppImage|deb)$/.test(a.name)))
    .sort((a,b)=>new Date(b.published_at)-new Date(a.published_at))[0]||null;
}
