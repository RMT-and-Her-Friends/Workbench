import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {ChevronLeft, ChevronRight, CornerUpLeft, Pin} from 'lucide-react'
import {locate, type Item, type Step} from './model'
import {stepLabel} from './catalog'

export const display=(v:unknown)=>typeof v==='string'?v:JSON.stringify(v)
export type TraceEntry = {
  macroId?:string
  arguments?:unknown
  output?:unknown
  id:string
  path?:string
  value:number|string
  variables:Record<string,number|string>
  unknown?:boolean
  retries?:{error:string;elapsed:number}[]
  ignored?:string
  error?:string
  elapsed?:number
}
export type Instance = {
  run:string
  debug:boolean
  paused:boolean
  manual:boolean
  heldPause?:boolean
  unfocused:boolean
  current:TraceEntry|null
  last:Record<string,TraceEntry>
}
type HookFailure={macro:string;hook:'onEnd'|'onStop';hookError:string}
export type RecordRow={
  id:string
  started:number
  status:string
  details:{hookError?:string;source?:string;error?:string;elapsed?:number;trace?:(TraceEntry|HookFailure)[];omitted?:number}
}
type Snapshot={snapshot:Item&{called?:Record<string,Item>};details:RecordRow['details']}
const labels:Record<string,string>={unknown:'结果未知',ignored:'有忽略项',running:'运行中',failed:'执行失败',success:'执行完成',stopped:'已停止',interrupted:'中断'}

export function Values({entry,previous,pins=[],toggle}:{
  entry:TraceEntry;previous?:TraceEntry;pins?:string[];toggle?:(name:string)=>void
}){
  const entries=Object.entries(entry.variables)
  entries.sort(([a],[b])=>Number(pins.includes(b))-Number(pins.includes(a)))
  return <div className="values">
    <h3>变量快照</h3>
    {entries.length===0&&<small>此步骤没有变量</small>}
    {entries.map(([name,value])=>{
      const before=previous?.variables[name]
      return <div className="row" key={name}>
        <span>{name}</span>
        <code>{before!=null&&display(before)!==display(value)&&entry.macroId===previous?.macroId&&<small>{display(before)} → </small>}{display(value)}</code>
        {toggle&&<button title={pins.includes(name)?'取消关注':'固定关注'} aria-pressed={pins.includes(name)} onClick={()=>toggle(name)}><Pin/></button>}
      </div>
    })}
  </div>
}

export function HistoryPanel({item,version,jump}:{item:Item;version:string;jump:(id:string)=>void}){
  const [filter,setFilter]=useState('')
  const [offset,page]=useState(0)
  const [rows,list]=useState<RecordRow[]>([])
  const [id,select]=useState('')
  const [detail,show]=useState<Snapshot>()
  const [limit,expand]=useState(100)
  const [error,fail]=useState('')
  const selected=rows.find(r=>r.id===id)
  useEffect(()=>{
    let live=true
    invoke<RecordRow[]>('history',{id:item.id,status:filter||null,offset}).then(data=>{
      if(live){list(data);fail('')}
    }).catch(e=>{if(live)fail(String(e))})
    return ()=>{live=false}
  },[item.id,filter,offset,version])
  useEffect(()=>{
    let live=true
    show(undefined)
    expand(100)
    if(selected)invoke<Snapshot>('run_details',{id:item.id,run:selected.id}).then(data=>{
      if(live)show(data)
    }).catch(e=>{if(live)fail(String(e))})
    return ()=>{live=false}
  },[item.id,selected])
  const trace=detail?.details.trace??[]
  return <div className="scroll records">
    <div className="row">
      <select aria-label="按结果筛选" value={filter} onChange={e=>{setFilter(e.target.value);page(0);select('')}}>
        <option value="">全部结果</option>
        {Object.entries(labels).map(([value,name])=><option key={value} value={value}>{name}</option>)}
      </select>
      <div className="actions">
        <button disabled={!offset} onClick={()=>page(offset-50)} title="上一页"><ChevronLeft/></button>
        {offset/50+1}
        <button disabled={rows.length<50} onClick={()=>page(offset+50)} title="下一页"><ChevronRight/></button>
      </div>
    </div>
    {error&&<em>{error}</em>}
    {!rows.length&&<p>暂无符合条件的运行记录</p>}
    {rows.map(row=><div key={row.id}>
      <button className={'record '+(row===selected?'active':'')} aria-expanded={selected===row} onClick={()=>select(selected===row?'':row.id)}>
        <span>{new Date(row.started).toLocaleString()}</span>
        <small>{row.details.source}</small>
        <span>{labels[row.status]}</span>
        <small>{row.details.elapsed!=null&&row.details.elapsed+' ms'}</small>
      </button>
      {row===selected&&detail&&<div className="trace">
        {row.status==='interrupted'&&<em>运行意外中断，无法确认输入是否已释放。请检查目标窗口和按键状态。</em>}
        <div className="row"><h3>{detail.snapshot.name} · 执行时版本</h3><small>启动延迟 {detail.snapshot.delay??0} ms</small></div>
        {detail.details.hookError&&<em>关联宏启动失败 · {detail.details.hookError}</em>}
        {detail.details.error&&<em>{detail.details.error}</em>}
        {!!detail.details.omitted&&<p>已省略较早的 {detail.details.omitted} 条轨迹</p>}
        {trace.slice(0,limit).map((entry,i)=>{
          if('hookError' in entry){
            const name=detail.snapshot.called?.[entry.macro]?.name??entry.macro
            return <p key={i}><em>「{name}」{entry.hook==='onEnd'?'结束':'停止'}后关联宏启动失败 · {entry.hookError}</em></p>
          }
          const previous=trace[i-1]
          const child=entry.macroId&&entry.macroId!==item.id?detail.snapshot.called?.[entry.macroId]:undefined
          const step=locate((child??detail.snapshot).steps,entry.id)?.step
          const live=!child&&locate(item.steps,entry.id)?.step
          return <details key={i}>
            <summary>{entry.path??i+1}　{step?stepLabel(step):'指令'}　{child?.name}　{display(entry.value)}　<small>{entry.elapsed} ms</small></summary>
            {entry.arguments!==undefined&&<div>传入 {display(entry.arguments)}</div>}
            {entry.output!==undefined&&<div>接收 {display(entry.output)}</div>}
            <div className="row">原始参数 {step?.value}
              <button disabled={!live} onClick={()=>jump(entry.id)}><CornerUpLeft/>{child?'子宏快照':!live?'步骤已移除':live.value!==step?.value?'定位已修改的步骤':'定位步骤'}</button>
            </div>
            {entry.retries?.map((r,i)=><small key={i}>第 {i+1} 次 · {r.error} · {r.elapsed} ms</small>)}
            {entry.unknown&&<em>结果未知，请核对目标状态，已停止后续步骤</em>}
            {entry.ignored&&<small>已忽略 · {entry.ignored}</small>}
            {entry.error&&<em>{entry.error}</em>}
            <Values entry={entry} previous={previous&&'variables' in previous?previous:undefined}/>
          </details>
        })}
        {trace.length>limit&&<button onClick={()=>expand(limit+100)}>显示更多步骤</button>}
      </div>}
    </div>)}
  </div>
}
