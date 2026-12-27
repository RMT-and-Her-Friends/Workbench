export const repeats = [['once','仅一次'],['daily','每天'],['weekly','每周'],['monthly','每月']]
export const weekdays = Array.from('一二三四五六日',s => '周'+s)

const pad = n => String(n).padStart(2,'0')
const localDate = now => String(now.getFullYear()).padStart(4,'0')+'-'+pad(now.getMonth()+1)+'-'+pad(now.getDate())
const iso = day => day.toISOString().slice(0,10)
const validDate = s => typeof s === 'string' && /^\d{4}-\d\d-\d\d$/.test(s) && !s.startsWith('0000')
  && Number.isFinite(Date.parse(s)) && iso(new Date(s)) === s

// Preserve action arguments, identity and the selected time when changing modes.
export function setRepeat(t,repeat,now = new Date()) {
  t.kind = 'schedule'
  t.repeat = repeat
  delete t.date
  delete t.weekdays
  delete t.day
  if (repeat === 'once') {
    t.date = t.startDate || localDate(now)
    delete t.startDate
    delete t.endDate
  }
  if (repeat === 'weekly') t.weekdays = [now.getDay() || 7]
  if (repeat === 'monthly') t.day = now.getDate()
}

export function calendarIssue(t) {
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(t.time)) return '请填写启动时刻。'
  if (t.kind === 'daily') return ''
  if (t.repeat === 'once') return validDate(t.date) ? '' : '请填写启动日期。'
  if (t.startDate !== undefined && !validDate(t.startDate)) return '请检查开始日期。'
  if (t.endDate !== undefined && !validDate(t.endDate)) return '请检查结束日期。'
  if (t.startDate && t.endDate && t.startDate > t.endDate) return '结束日期不能早于开始日期。'
  if (t.repeat === 'daily') return ''
  if (t.repeat === 'weekly') {
    const days = t.weekdays
    return Array.isArray(days) && days.length && days.every(n => Number.isInteger(n) && n >= 1 && n <= 7)
      && new Set(days).size === days.length ? '' : '请至少选择一个星期几。'
  }
  if (t.repeat === 'monthly') return t.day === 'last' || (Number.isInteger(t.day) && t.day >= 1 && t.day <= 31)
    ? '' : '请选择每月启动的日期。'
  return '请选择重复方式。'
}

export function calendarName(t) {
  if (t.repeat === 'once') return '仅一次 · '+t.date+' '+t.time
  let name = '每天'
  if (t.repeat === 'weekly') name = '每'+t.weekdays.map(n => weekdays[n-1]).join('、')
  if (t.repeat === 'monthly') name = t.day === 'last' ? '每月最后一天' : '每月 '+t.day+' 日'
  return name+' '+t.time+(t.startDate ? ' · 从 '+t.startDate : '')+(t.endDate ? ' · 至 '+t.endDate : '')
}

// A preview of the civil date only. The native scheduler determines whether
// that local minute actually occurs (e.g. during a daylight-saving change).
export function calendarPreview(t,now = new Date()) {
  const issue = calendarIssue(t)
  if (issue) return issue
  const today = localDate(now)
  const passed = pad(now.getHours())+':'+pad(now.getMinutes()) >= t.time
  const start = t.repeat === 'once' ? t.date : t.startDate
  const end = t.repeat === 'once' ? t.date : t.endDate
  const day = new Date(start > today ? start : today)
  if (passed && iso(day) === today) day.setUTCDate(day.getUTCDate()+1)
  // Two consecutive months cannot both lack the requested day.
  for (let i = 0; i < 62 && day.getUTCFullYear() <= 9999; i++) {
    const date = iso(day)
    if (end && date > end) break
    const weekday = day.getUTCDay() || 7, number = day.getUTCDate()
    day.setUTCDate(number+1)
    if (t.repeat === 'weekly' && !t.weekdays.includes(weekday)) continue
    if (t.repeat === 'monthly' && (t.day === 'last' ? day.getUTCDate() !== 1 : number !== t.day)) continue
    return '下次计划 · '+date+' '+t.time
  }
  return '当前日期范围内没有后续计划。'
}


export function intervalIssue(t) {
  if(!Number.isInteger(t.seconds)||t.seconds<1||t.seconds>86400)return '请输入 1 至 86400 之间的整数秒数。'
  if(t.startAt===undefined&&t.endAt===undefined)return ''
  const valid=v=>Number.isInteger(v)&&v>=0&&v<=253402300799000&&v%1000===0
  if(!valid(t.startAt))return '请选择周期起点。'
  if(t.endAt!==undefined&&(!valid(t.endAt)||t.endAt<t.startAt))return '请检查结束时间，不能早于周期起点。'
  return ''
}

export function localStamp(ms) {
  if(!Number.isFinite(ms))return ''
  const d=new Date(ms)
  return localDate(d)+'T'+[d.getHours(),d.getMinutes(),d.getSeconds()].map(pad).join(':')
}

export function parseStamp(text) {
  const ms=new Date(text).getTime()
  return localStamp(ms)===(text.length===16?text+':00':text)?ms:NaN
}

export function nextInterval(t,now=Date.now()) {
  if(intervalIssue(t)||t.startAt===undefined)return
  const every=t.seconds*1000
  const next=now<t.startAt?t.startAt:now+every-(now-t.startAt)%every
  return t.endAt===undefined||next<=t.endAt?next:undefined
}
