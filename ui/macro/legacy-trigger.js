import {keys,modifiers} from './hotkeys.js'
import {intervalIssue,localStamp,parseStamp} from './calendar.js'
import {windowIssue} from './window.js'

// MacroRuntimeHelpers resolves the module's foreground filter independently
// of the window referenced by individual commands. Never treat handles,
// variables or AHK criteria in a title as a persistent window selector.
export function legacyWindow(text){
  if(typeof text!=='string'||text.length>1538||!text.isWellFormed()||/[{}|]|ahk_(?:id|pid|group|class|exe)/i.test(text))return
  const fields=text.split('⎖')
  if(fields.length!==3)return
  const [titleContains,cls,process]=fields
  const selector={...(titleContains&&{titleContains}),...(cls&&{class:cls}),...(process&&{process})}
  if(!windowIssue(selector))return selector
}

const keyAliases=new Map(Object.entries({
  pgup:'pageup',pgdn:'pagedown',del:'delete',ins:'insert',bs:'backspace',escape:'esc',
  left:'arrowleft',right:'arrowright',up:'arrowup',down:'arrowdown',
}))
function shortcut(text) {
  if(!text||text.length>96)return
  const symbols={'^':'Ctrl','!':'Alt','+':'Shift'}
  const parts=[]
  while(Object.hasOwn(symbols,text[0])){
    parts.push(symbols[text[0]])
    text=text.slice(1)
  }
  const tokens=text.split(/\+| & /)
  const key=tokens.pop().toLowerCase()
  for(const token of tokens)parts.push(modifiers.find(m=>m.toLowerCase()===token.toLowerCase()))
  const alias=keyAliases.get(key)??key
  const main=keys.find(k=>k.toLowerCase()===alias)
  if(!main||parts.includes(undefined)||parts.length!==new Set(parts).size)return
  const chord=[...modifiers.filter(m=>parts.includes(m)),main].join('+')
  return chord==='Ctrl+Alt+End'?undefined:chord
}

const modes=['press','release','hold','toggle','longPress','doublePress']
const oldModes=['按下','松开','松止','开关','长按','双击']
const uint=v=>typeof v==='string'&&/^\d{1,15}$/.test(v)?Number(v):Number.isSafeInteger(v)&&v>=0?v:NaN
const choice=(value,names)=>names.includes(value)?value:names[uint(value)-1]

function hotkey(meta,text,front){
  const key=shortcut(text)
  const mode=modes[oldModes.indexOf(choice(meta.TriggerType??1,oldModes))]
  if(!key||!mode||![undefined,'',0,'0',false,'false'].includes(meta.UnorderedTrigger))return
  const rule={kind:'hotkey',key,mode}
  if(front!==undefined&&front!==''){
    rule.window=legacyWindow(front)
    if(!rule.window)return
  }
  if(mode==='longPress'||mode==='doublePress'){
    const ms=uint(meta.HoldTime??500)
    if(!(ms>=50&&ms<=10000))return
    // TriggerKeyData starts the double-press window at 300 ms and takes
    // the minimum of all active rules for the same chord.
    rule.thresholdMs=mode==='longPress'?ms:Math.min(ms,300)
  }
  return rule
}

// AHK TimeStrToStamp does DateDiff from local 1970-01-01. Its apparent
// Unix milliseconds encode wall-clock fields, without a time-zone offset.
function instant(data,part){
  const stamp=data[part+'Stamp'],time=data[part+'Time']
  if(stamp===undefined&&data.StampUnit===undefined&&/^\d{14}$/.test(String(uint(time)))){
    return parseStamp(String(time).replace(/^(....)(..)(..)(..)(..)(..)$/,'$1-$2-$3T$4:$5:$6'))
  }
  const ms=uint(stamp)*(data.StampUnit==='ms'?1:1000)
  if(!(ms<=253402300799000)||ms%1000)return NaN
  return parseStamp(new Date(ms).toISOString().slice(0,19))
}

function seconds(count,unit){
  const units=['秒','分钟','小时','天','周']
  return uint(count)*[1,60,3600,86400,604800][units.indexOf(choice(unit,units))]
}

function timing(meta,files){
  const id=meta.TimingSerial
  if(typeof id!=='string'||id.length>128||!/^Timing\d+$/.test(id))return
  const raw=(files['timingfile.toml']??files['timingfile.ini'])?.UserSettings?.[id]
  if(typeof raw!=='string'||raw.length>4096)return
  let d
  try{d=JSON.parse(raw)}catch{return}
  if(!d||![undefined,'',id].includes(d.SerialStr)||![undefined,'ms'].includes(d.StampUnit))return
  // Version 1.1 assigned different meanings to 2..7 in calendar records.
  let type=d.Type,unit=d.CustomUnit,count=d.CustomInterval
  if(d.StampUnit===undefined&&d.StartTime!==undefined&&Number.isInteger(uint(type))){
    const code=uint(type)
    if(code>=2&&code<=5){
      unit=['小时','天','周','月'][code-2]
      count=1
    }
    type=['单次','周期触发','周期触发','周期触发','周期触发','软件启动时','周期触发'][code-1]
  }
  type=type==='自定义'?'周期触发':choice(type,['单次','软件启动时','周期触发'])
  const duration=choice(d.DurationMode??1,['无限制','固定时长'])
  if(!type||!duration)return
  const rule={}
  if(duration==='固定时长'){
    rule.maxRunSeconds=seconds(d.Duration,d.DurationUnit)
    if(!(rule.maxRunSeconds>0&&rule.maxRunSeconds<=604800))return
  }
  if(type==='软件启动时')return {...rule,kind:'startup'}
  const startAt=instant(d,'Start')
  if(!Number.isFinite(startAt))return
  if(d.EndStamp!==undefined?uint(d.EndStamp)!==0:d.EndTime){
    const end=instant(d,'End')
    if(!(end>startAt))return
    // The old upper bound is exclusive. The workbench includes its final second.
    if(type==='周期触发')rule.endAt=end-1000
  }
  if(type==='单次'){
    const [date,time]=localStamp(startAt).split('T')
    if(!time.endsWith(':00'))return
    return {...rule,kind:'schedule',repeat:'once',date,time:time.slice(0,5)}
  }
  Object.assign(rule,{kind:'interval',seconds:seconds(count,unit),startAt})
  if(!intervalIssue(rule))return rule
}

export function convertTrigger(row,entry,uuid,files){
  const {meta,module={},symbol}=row
  const text=String(meta.TK??'').trim()
  // Consolidated tables retain paths from their original tabs. A submacro
  // is called by ID even if a stale keyboard binding was saved with it.
  const original=row.key.split('.',1)[0]
  const table=symbol||'Normal'
  const sub=original==='SubMacro'||table==='SubMacro'||module.Kind==='SubMacro'
  const special=['Wheel','Panel','Replace'].includes(module.Kind)||['Menu','UI','Replace'].includes(table)||original==='Replace'
  const source=sub?'SubMacro':special?(module.Kind||table):meta.TriggerSource||(table==='Normal'?'Keyboard':table)
  let rule
  if(source==='Keyboard'&&text)rule=hotkey(meta,text,module.FrontInfo)
  if(source==='Timing'&&[undefined,''].includes(module.FrontInfo))rule=timing(meta,files)
  if(rule){
    entry.item.triggers=[{id:uuid(),...rule,enabled:false}]
    if(rule.kind==='interval')entry.warnings.push('已按本机时区转换周期起点，跨夏令时的触发时刻请复核。')
    if(rule.mode==='doublePress')entry.warnings.push('双击间隔按此项设置转换，旧版同键多条规则共用最短间隔。')
  }else if(text||!['Keyboard','SubMacro'].includes(source)&&!special){
    const detail=source==='Timing'?meta.TimingSerial:text
    entry.warnings.push('请重新设置旧触发方式 '+[source,detail].filter(Boolean).join(' · ').slice(0,120))
  }
  // TriggerBindings holds previous choices, not concurrently active triggers.
  if(meta.TriggerBindings&&String(meta.TriggerBindings).trim()!=='{}')
    entry.warnings.push('旧版切换触发来源时暂存的其他绑定未导入。')
  if(module.TK||module.ForbidHotkey)entry.warnings.push('模块的触发方式或禁用快捷键未绑定。')
}
