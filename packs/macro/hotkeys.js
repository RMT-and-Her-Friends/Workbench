export const modifiers = ['Ctrl','Alt','Shift']
const functionKeys = Array.from({length:24},(_,i) => 'F'+(i+1))
export const keys = [...functionKeys,...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789',
  'Space','Enter','Tab','Backspace','Insert','Delete','Home','End','PageUp','PageDown',
  'ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Esc',...Array.from('0123456789',n => 'Numpad'+n)]


export const hotkeyModes = [
  ['press','按下'],['release','松开'],['longPress','长按'],['doublePress','双击'],
  ['hold','松开停止'],['toggle','开关运行']
]

// A full title can rule out a substring. Two substrings can coexist.
export function canOverlap(a,b) {
  const normalize=v=>typeof v==='string'?{title:v}:v??{}
  const x=normalize(a),y=normalize(b)
  if(x.process&&y.process&&x.process.toLowerCase()!==y.process.toLowerCase())return false
  if(x.class&&y.class&&x.class!==y.class)return false
  if(x.title&&y.title)return x.title===y.title
  return (!x.title||x.title.includes(y.titleContains??''))&&(!y.title||y.title.includes(x.titleContains??''))
}

export function legacyPeers(rule,items) {
  if(!rule.enabled||rule.sharing||rule.kind!=='hotkey')return []
  return items.flatMap(item=>(item.triggers??[]).filter(t=>t.enabled&&t.id!==rule.id&&
    t.kind==='hotkey'&&t.sharing!=='new'&&t.key===rule.key&&canOverlap(t.window,rule.window))
    .map(t=>item.name+' · '+hotkeyName(t)+' · '+JSON.stringify(t.window??'任意窗口')))
}

export function hotkeyName(t) {
  const mode=hotkeyModes.find(([id])=>id===t.mode)
  return !mode||t.mode==='press'?t.key:mode[1]+' '+t.key
}
