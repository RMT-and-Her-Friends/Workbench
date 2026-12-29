export function h(tag, cls, ...children) {
  const el = document.createElement(tag)
  if (cls) el.className = cls
  for (const child of children) if (child != null) el.append(child)
  return el
}

const paths = {
  grid:'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  replace:'M3 4h7v6H3zM14 14h7v6h-7zM14 6h3a2 2 0 0 1 2 2v2m-3-2 3 3 3-3M10 18H7a2 2 0 0 1-2-2v-2m-3 2 3-3 3 3',
  star:'m12 2.8 2.9 5.9 6.5.95-4.7 4.6 1.1 6.5-5.8-3.1-5.8 3.1 1.1-6.5-4.7-4.6 6.5-.95Z',
  journal:'M5 3h14a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1Zm3 5h8M8 12h8M8 16h5',
  upload:'M12 15V3m-5 5 5-5 5 5M4 15v5h16v-5',
  download:'M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5',
  filter:'M3 6h18M6 12h12M9 18h6',
  macro:'M5 8a3 3 0 1 0 0-6 3 3 0 1 0 0 6Zm14 14a3 3 0 1 0 0-6 3 3 0 1 0 0 6ZM5 8v7a4 4 0 0 0 4 4h7M8 5h11v7m-4-4 4 4 4-4',
  play:'M6 4v16l13-8Z',
  debug:'M9 7V5a3 3 0 0 1 6 0v2M6 8h12v7a6 6 0 0 1-12 0zM6 9 3 6m15 3 3-3M6 13H2m16 0h4M7 18l-4 2m14-2 4 2m-9-7v8',
  pause:'M8 5v14M16 5v14',
  step:'M5 5v14l10-7zM19 5v14',
  folder:'M2 6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2Z',
  'folder-plus':'M2 6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2ZM9 13h6m-3-3v6',
  plus:'M5 12h14M12 5v14',
  note:'M5 3h14a2 2 0 0 1 2 2v10l-6 6H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2ZM15 21v-6h6M7 8h10M7 12h6',
  ungroup:'M3 9V4h5M16 4h5v5M21 15v5h-5M8 20H3v-5M9 8l-4 4 4 4m6-8 4 4-4 4M5 12h14',
  cut:'M9 7a3 3 0 1 1-6 0 3 3 0 1 1 6 0Zm0 10a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM8.5 8.5 21 20M8.5 15.5 21 4',
  paste:'M9 4H6a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2h-3M9 3h6v4H9zM8 12h8m-8 4h5',
  duplicate:'M9 8h11v13H9zM5 16H3V3h11v2m-2 9.5h5m-2.5-2.5v5',
  more:'M4 12h.01M12 12h.01M20 12h.01',
  branch:'M6 3v12a5 5 0 0 0 5 5h9M6 12a5 5 0 0 1 5-5h9m-3-3 3 3-3 3m0 7 3 3-3 3',
  keyboard:'M3 5h18a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1ZM6 9h.1m4 0h.1m4 0h.1m4 0h.1M6 12h.1m4 0h.1m4 0h.1m4 0h.1M9 15h6',
  'image-search':'M20 9V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h5M3 16l5-6 3 4m1-7h.1M20 16a4 4 0 1 1-8 0 4 4 0 1 1 8 0Zm-1 3 3 3',
  scan:'M3 8V3h5m8 0h5v5M3 16v5h5m8 0h5v-5M7 8h10m-5 0v9m-3 0h6',
  clock:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0ZM12 6v6l4 2',
  grip:'M9 5h.01M15 5h.01M9 12h.01M15 12h.01M9 19h.01M15 19h.01',
  disable:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM6 6l12 12',
  up:'m6 15 6-6 6 6',
  screen:'M2 4h20v13H2zm6 17h8m-4-4v4',
  tools:'M4 7h3m5 0h8M4 17h8m5 0h3M12 7a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0M17 17a2.5 2.5 0 1 1-5 0 2.5 2.5 0 1 1 5 0',
  lock:'M7 10V7a5 5 0 0 1 10 0v3M6 10h12a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2zM12 14v3',
  logo:'M6 10C2 3 4 0 6 1Q8 1 11 8H13Q16 1 18 1C21 1 22 4 18 10C25 18 19 23 12 23S0 18 6 10ZM8 14v2h1v-2ZM15 14v2h1v-2Z',
  close:'M6 6l12 12M18 6 6 18',
  down:'m5 9 7 7 7-7',
  search:'M16 16l5 5m-3-11A8 8 0 1 1 2 10a8 8 0 1 1 16 0',
  settings:'M10 2h4l.8 2.6 2 .9 2.5-1.1 2.2 3.7-2 2v3.8l2 2-2.2 3.7-2.5-1.1-2 .9L14 22h-4l-.8-2.6-2-.9-2.5 1.1L2.5 16l2-2v-4l-2-2 2.2-3.6 2.5 1.1 2-.9zM15.6 12a3.6 3.6 0 1 1-7.2 0 3.6 3.6 0 1 1 7.2 0',
  sidebar:'M3 4h18v16H3Zm6 0v16',
  reload:'M19 9a8 8 0 1 0 0 7m0-13v6h-6',
  check:'M4 12l5 5L20 6',
  trash:'M3 6h18M9 6V3h6v3M7 6l1 15h8l1-15M10 10v7m4-7v7',
  refresh:'M19 9a8 8 0 1 0 0 7m0-13v6h-6',
  undo:'M8 4 3 9l5 5M3 9h12a5 5 0 0 1 0 10h-4',
  redo:'M16 4l5 5-5 5M21 9H9a5 5 0 0 0 0 10h4',
  minimize:'M4 12h16',
  maximize:'M5 5h14v14H5z',
  restoreWindow:'M4 8h12v12H4zM8 8V4h12v12h-4',
  compose:'M13 4H6a3 3 0 0 0-3 3v11a3 3 0 0 0 3 3h11a3 3 0 0 0 3-3v-7M10 14l.7-3.7L18 3a2.1 2.1 0 1 1 3 3l-7.3 7.3z',
  pen:'M4 16 16.5 3.5a2 2 0 0 1 3 0l1 1a2 2 0 0 1 0 3L8 20l-5 1zM14 6l4 4M12 21h9',
  arrow:'M12 20V4M4.5 11.5 12 4l7.5 7.5',
  stop:'M6 6h12v12H6z',
  layers:'M2 7.5 12 2l10 5.5L12 13zM2 12l10 5.5L22 12M2 16.5 12 22l10-5.5',
  idea:'M9 17c0-3.4-4-3.7-4-8a7 7 0 1 1 14 0c0 4.3-4 4.6-4 8zM10 21h4',
  code:'m7 6-5 6 5 6m10-12 5 6-5 6M14 3l-4 18',
  clip:'m20 11-8.8 8.8a5.4 5.4 0 0 1-7.6-7.6l9-9a3.8 3.8 0 0 1 5.4 5.4L9.1 17.5a2 2 0 1 1-2.8-2.8L14 7',
  copy:'M11 8h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-8a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2zM15 5V4a1 1 0 0 0-1-1H5a2 2 0 0 0-2 2v9a1 1 0 0 0 1 1h2',
}

export function icon(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg','svg')
  svg.setAttribute('viewBox','0 0 24 24')
  svg.setAttribute('aria-hidden','true')
  const path = document.createElementNS(svg.namespaceURI,'path')
  path.setAttribute('d',paths[name])
  svg.classList.add('icon','i-'+name)
  svg.append(path)
  return svg
}
