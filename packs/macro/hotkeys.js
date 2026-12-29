export const modifiers = ['Ctrl','Alt','Shift']
const functionKeys = Array.from({length:24},(_,i) => 'F'+(i+1))
export const keys = [...functionKeys,...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789',
  'Space','Enter','Tab','Backspace','Insert','Delete','Home','End','PageUp','PageDown',
  'ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Esc',...Array.from('0123456789',n => 'Numpad'+n)]


export const hotkeyModes = [
  ['press','按下'],['release','松开'],['longPress','长按'],['doublePress','双击'],
  ['hold','松开停止'],['toggle','开关运行']
]

export function sameScope(a,b) {
  if(a===undefined||b===undefined)return true
  const normalize=v=>typeof v==='string'?{title:v}:v
  const x=normalize(a),y=normalize(b)
  return x?.title===y?.title && x?.titleContains===y?.titleContains && x?.class===y?.class &&
    x?.process?.toLowerCase()===y?.process?.toLowerCase()
}

export function hotkeyName(t) {
  const mode=hotkeyModes.find(([id])=>id===t.mode)
  return !mode||t.mode==='press'?t.key:mode[1]+' '+t.key
}
