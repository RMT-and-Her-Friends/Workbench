import {h} from '../../sdk/core.js'

// Keep model output inert. Text, links and image descriptions never become HTML,
// navigation targets, or network requests. Only fixed elements are constructed.
function inline(parent, text, depth = 0) {
  if (depth >= 8) return parent.append(text)
  const markers = /\\[\\`*_[\]{}()#+.!~|>-]|`+|\*{1,3}|_{1,3}|~~|!?\[([^\]\n]{1,512})\]\(([^)\n]{1,2048})\)/g
  let start = 0
  for (let match; (match = markers.exec(text));) {
    const [token, label, url] = match
    const left = markers.lastIndex
    let node
    if (token[0] === '\\') node = token[1]
    else if (label !== undefined) {
      // Display the actual address alongside the label, never a disguised link.
      node = h('span', 'link-text', label)
      if (/^https?:\/\//i.test(url) && label !== url && token[0] !== '!') node.append(' (' + url + ')')
    } else {
      const code = token[0] === '`'
      if (!code && (/\s/.test(text[left]) ||
        (token[0] === '_' && /[a-z0-9]/i.test(text[match.index - 1] ?? '')))) continue
      const right = text.indexOf(token, left)
      if (right <= left || (!code && /\s/.test(text[right - 1]))) continue
      const body = text.slice(left, right)
      if (code) node = h('code', '', body)
      else {
        node = h(token === '~~' ? 'del' : token.length === 1 ? 'em' : 'strong')
        inline(node, body, depth + 1)
        if (token.length === 3) node = h('em', '', node)
      }
      markers.lastIndex = right + token.length
    }
    parent.append(text.slice(start, match.index), node)
    start = markers.lastIndex
  }
  parent.append(text.slice(start))
}

function codeBlock(info, source) {
  const en = document.documentElement.lang.startsWith('en')
  const language = info.trim().split(/\s+/)[0]
  const label = /^[\w.+#-]{1,32}$/.test(language) ? language : en ? 'Code' : '代码'
  const button = h('button', 'copy-code', en ? 'Copy code' : '复制代码')
  button.type = 'button'
  button.dataset.role = 'copy-code'
  button.onclick = async () => {
    const original = button.textContent
    button.disabled = true
    try {
      await globalThis.workspaceClipboard.writeText(source)
      button.textContent = en ? 'Copied' : '已复制'
    } catch {
      button.textContent = en ? 'Copy failed' : '复制失败'
    }
    setTimeout(() => { button.disabled = false; button.textContent = original }, 1600)
  }
  return h('div', 'code-block',
    h('div', 'code-header', h('span', 'code-language', label), button),
    h('pre', '', h('code', '', source)))
}

const fence = /^ {0,3}(`{3,}|~{3,})(.*)$/
const heading = /^ {0,3}(#{1,6})[ \t]+(.+)$/
const quote = /^ {0,3}> ?/
const rule = /^ {0,3}(?:-{3,}|\*{3,}|_{3,})[ \t]*$/
const item = /^( {0,3})([-*+]|\d{1,9}[.)])[ \t]+(.*)$/
const ordered = marker => /^\d/.test(marker)
const cells = line => line.trim().replace(/^\||\|$/g, '').split(/(?<!\\)\|/).map(s => s.trim())

function tableStart(lines, i) {
  if (!lines[i].includes('|') || !lines[i+1]?.includes('|')) return false
  const divider = cells(lines[i+1])
  return divider.every(s => /^:?-+:?$/.test(s)) && divider.length === cells(lines[i]).length
}

function tableRow(line, tag) {
  const row = h('tr')
  for (const text of cells(line)) {
    const cell = h(tag)
    inline(cell, text)
    row.append(cell)
  }
  return row
}

function blocks(parent, lines, depth = 0) {
  if (depth >= 12) return parent.append(lines.join('\n'))
  let i = 0
  while (i < lines.length) {
    const line = lines[i]
    if (!line.trim()) { i++; continue }
    const open = line.match(fence)
    if (open) {
      const start = ++i
      // An unfinished fence is normal while the response is streaming.
      while (i < lines.length) {
        const end = lines[i].trim()
        if (end.startsWith(open[1]) && (open[1][0] === '`' ? /^`+$/.test(end) : /^~+$/.test(end))) break
        i++
      }
      parent.append(codeBlock(open[2], lines.slice(start, i).join('\n')))
      i++
      continue
    }
    const title = line.match(heading)
    if (title) {
      const el = h('h' + title[1].length)
      inline(el, title[2])
      parent.append(el)
      i++
      continue
    }
    if (rule.test(line)) { parent.append(h('hr')); i++; continue }
    if (quote.test(line)) {
      const rows = []
      while (i < lines.length && quote.test(lines[i])) rows.push(lines[i++].replace(quote, ''))
      const el = h('blockquote')
      blocks(el, rows, depth + 1)
      parent.append(el)
      continue
    }
    const first = line.match(item)
    if (first) {
      const numbered = ordered(first[2])
      const list = h(numbered ? 'ol' : 'ul')
      if (numbered) list.start = parseInt(first[2], 10)
      while (i < lines.length) {
        const current = lines[i].match(item)
        if (!current || ordered(current[2]) !== numbered || current[1] !== first[1]) break
        const li = h('li')
        inline(li, current[3])
        const indent = current[1].length + current[2].length + 1
        const nested = []
        i++
        while (i < lines.length && lines[i].startsWith(' '.repeat(indent))) nested.push(lines[i++].slice(indent))
        if (nested.length) blocks(li, nested, depth + 1)
        list.append(li)
      }
      parent.append(list)
      continue
    }
    if (tableStart(lines, i)) {
      const body = h('tbody')
      const table = h('table', '', h('thead', '', tableRow(line, 'th')), body)
      i += 2
      while (i < lines.length && lines[i].includes('|') && !fence.test(lines[i])) body.append(tableRow(lines[i++], 'td'))
      parent.append(h('div', 'table-wrap', table))
      continue
    }
    const p = h('p')
    inline(p, lines[i++])
    while (i < lines.length && lines[i].trim() && ![fence, heading, quote, rule, item].some(re => re.test(lines[i])) && !tableStart(lines,i)) {
      p.append(h('br'))
      inline(p, lines[i++])
    }
    parent.append(p)
  }
}

export function markdown(text) {
  const fragment = document.createDocumentFragment()
  blocks(fragment, String(text ?? '').split(/\r\n?|\n/))
  return fragment
}
