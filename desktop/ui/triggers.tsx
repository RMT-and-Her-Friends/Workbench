import {Strategies,describeStrategy,useStrategies} from './strategies'
import {GuardEditor,Argument,useCatalog,group} from './conditions'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {useState,useEffect} from 'react'
import {createPortal} from 'react-dom'
import {Plus,Trash2} from 'lucide-react'
import type {Context,Item,Rule} from './model'

const kinds={edge:'条件由假变真',event:'扩展事件',device:'设备',string:'字串',gesture:'鼠标手势',once:'单次定时',period:'周期定时',startup:'软件启动'}
const buttons:Record<string,string[]>={
  键盘:[...Array.from({length:24},(_,i)=>'F'+(i+1)),...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789','Space','Enter','Tab'],
  鼠标:['Mouse.Left','Mouse.Right','Mouse.Middle','Mouse.X1','Mouse.X2'],
  手柄:['A','B','X','Y','LS','RS','LB','RB','Start','Back','Up','Down','Left','Right'].map(k=>'Pad.'+k)
}
const when=(r:Rule)=>r.kind==='edge'?kinds.edge:r.kind==='event'?r.event??kinds.event:r.kind==='gesture'||r.kind==='string'?kinds[r.kind]+' '+(r.sequence??''):r.kind==='device'?r.button:r.kind==='once'?r.at?new Date(r.at).toLocaleString():'未设时间':r.kind==='period'?'每 '+r.interval+' 秒':kinds.startup
export function triggerSummary(item:Item){
  const rules=item.rules??[]
  const active=rules.find(r=>r.enabled)
  const first=item.hotkey||(rules.length?when(active??rules[0]):'')
  const more=rules.length+Number(!!item.hotkey)-1
  const off=item.enabled===false||first&&!item.hotkey&&!active
  return [first,more>0?'+'+more:'',off?'已停用':''].filter(Boolean).join(' · ')
}
function date(at:number){
  return new Date(at-new Date(at).getTimezoneOffset()*60000).toISOString().slice(0,19)
}

type Props=Context&{save:()=>Promise<number|null>;item?:Item;sidebar:HTMLElement|null}
export function Triggers({doc,edit,item,sidebar,save}:Props){
  const catalog=useCatalog()
  const strategies=useStrategies()
  const [active,set]=useState('')
  const [msg,report]=useState<string[]>([])
  const [filter,find]=useState('')
  const [chosen,choose]=useState('')
  const macros=doc.items.filter(it=>it.kind==='macro')
  const target=item??macros.find(it=>it.id===chosen)??macros[0]
  const list=macros.flatMap(it=>(it.rules??[]).map(r=>({it,r,key:it.id+'/'+r.id})))
  const current=list.find(x=>x.key===active)
  const eventLabel=(r:Rule)=>r.kind==='event'?catalog.entries.find(e=>e.id===r.event)?.label??when(r):when(r)
  function log(name:string,message:string){
    report(old=>[new Date().toLocaleTimeString()+' · '+name+' · '+message,...old].slice(0,6))
  }
  useEffect(()=>{
    if(!current)return
    const unsub=listen<{id:string;rule:string;message:string}>('rule-result',({payload:p})=>{
      if(p.id+'/'+p.rule===active)log(current.it.name,p.message)
    })
    return ()=>{void unsub.then(f=>f())}
  },[active,current?.it.name])
  function add(){
    if(!target)return
    const id=crypto.randomUUID()
    edit(d=>(d.items.find(it=>it.id===target.id)!.rules??=[]).push({id,enabled:false,kind:'device',action:'press',button:'F6',gesture:'normal',interval:60}))
    set(target.id+'/'+id);report([])
  }
  function update(it:Item,r:Rule,patch:Partial<Rule>){
    edit(d=>Object.assign(d.items.find(i=>i.id===it.id)!.rules!.find(x=>x.id===r.id)!,patch))
  }
  function details({it,r}:typeof list[number]){
    const patch=(value:Partial<Rule>)=>update(it,r,value)
    const event=catalog.entries.find(e=>e.event&&e.id===r.event)
    const timing=(key:'longMs'|'doubleMs'|'repeatMs'|'distance',label:string,fallback:number)=><label>{label}
      <input type="number" min={1} max={60000} defaultValue={r[key]??fallback} key={r.id+key} onBlur={e=>{
        const n=Math.max(1,Math.min(60000,Math.round(+e.target.value)||fallback))
        e.target.value=String(n);patch({[key]:n})
      }}/></label>
    const shared=macros.filter(m=>m.hotkey===r.button||m.rules?.some(x=>x!==r&&x.kind==='device'&&x.button===r.button))
    async function test(release=false){
      try{
        if(await save()===null)throw Error('保存失败')
        log(it.name,await invoke<string>('test_rule',{id:it.id,rule:r,release}))
      }catch(e){log(it.name,String(e))}
    }
    return <div className="settings scroll">
      <div className="row"><h3>{it.name}</h3><button title="删除规则" onClick={()=>edit(d=>{const row=d.items.find(i=>i.id===it.id)!;row.rules=row.rules!.filter(x=>x.id!==r.id)})}><Trash2/></button></div>
      <label>触发方式<select value={r.kind} onChange={e=>patch({kind:e.target.value as Rule['kind'],button:e.target.value==='gesture'?'Mouse.Right':'F6',sequence:'',guard:e.target.value==='edge'?r.guard??group():r.guard,event:undefined,value:undefined,front:false,enabled:false,action:'press',actions:r.actions,gesture:'normal'})}>
        {Object.entries(kinds).map(([k,label])=><option value={k} key={k}>{label}</option>)}</select></label>
      {r.kind==='period'&&<label>间隔（秒）<input type="number" min={1} value={r.interval??60} onChange={e=>patch({interval:+e.target.value})}/></label>}
      {r.kind==='once'&&<label>本地时间<input type="datetime-local" step="1" value={r.at?date(r.at):''} onChange={e=>patch({at:Date.parse(e.target.value)||undefined,enabled:false})}/></label>}
      {r.kind==='event'&&<>
        <select aria-label="扩展事件" value={r.event??''} onChange={e=>patch({event:e.target.value,value:undefined,enabled:false})}>
          <option value="">请选择事件</option>
          {catalog.entries.filter(e=>e.event).map(e=><option key={e.id} value={e.id}>{e.label}</option>)}
        </select>
        {event?<Argument spec={event} value={r.value} update={value=>patch({value})}/>:r.event&&<em>缺少事件插件 · {r.event}</em>}
      </>}
      {r.kind==='device'&&<>
        <label>触发键<select value={r.button} onChange={e=>patch({button:e.target.value})}>
          {Object.entries(buttons).map(([group,keys])=><optgroup key={group} label={group}>{keys.map(k=><option key={k}>{k}</option>)}</optgroup>)}
        </select></label>
        {!!shared.length&&<small>按键占用 · {shared.map(i=>i.name).join('、')} · 可同时执行</small>}
        <label>识别<select value={r.gesture} onChange={e=>patch({gesture:e.target.value})}>
          <option value="normal">普通</option><option value="long">长按</option><option value="double">双击</option>
          {r.action==='press'&&!r.actions?.some(a=>a.kind!=='press'||a.release)&&<option value="repeat">连续触发</option>}</select></label>
      </>}
      {r.kind==='device'&&r.gesture==='long'&&timing('longMs','长按时间（毫秒）',500)}
      {r.kind==='device'&&r.gesture==='double'&&timing('doubleMs','双击间隔（毫秒）',350)}
      {r.kind==='device'&&r.gesture==='repeat'&&timing('repeatMs','连续间隔（毫秒）',250)}
      {r.kind==='string'&&<label>灵动岛字串<input value={r.sequence??''} onChange={e=>patch({sequence:e.target.value})}/><small>在灵动岛输入并回车，完整匹配后执行。</small></label>}
      {r.kind==='gesture'&&<>
        <label>按住鼠标<select value={r.button} onChange={e=>patch({button:e.target.value})}>{buttons.鼠标.map(k=><option key={k}>{k}</option>)}</select></label>
        <div>移动后松开 · {r.sequence||'请选择方向'}</div>
        <div className="actions">{[...'←↑↓→'].map(k=><button key={k} disabled={(r.sequence?.length??0)>=8} onClick={()=>patch({sequence:(r.sequence??'')+k})}>{k}</button>)}
          <button onClick={()=>patch({sequence:r.sequence?.slice(0,-1)})}>撤回</button></div>
        {timing('distance','每段最小距离（像素）',24)}
        <small>同一方向合并。原鼠标操作仍然生效。</small>
      </>}
      <h3>{r.kind==='edge'?'触发条件':'生效条件'}</h3>
      {r.kind==='edge'&&<small>启用时先记录状态，之后仅在从不满足变为满足时触发。</small>}
      <GuardEditor node={r.guard} required={r.kind==='edge'} change={guard=>patch({guard})}/>
      {r.kind!=='string'&&<label><input type="checkbox" checked={!!r.front} onChange={e=>patch({front:e.target.checked})}/>仅在目标窗口位于前台时触发</label>}
      <Strategies rule={r} owner={it.id} macros={macros} catalog={strategies} patch={patch}/>
      <h3>触发测试</h3>
      <small>直接测试规则行为，会真实执行宏。不会消耗单次定时。</small>
      <div className="actions"><button onClick={()=>test()}>测试触发</button>{r.kind==='device'&&(r.actions||r.action==='hold')&&<button onClick={()=>test(true)}>松开</button>}</div>
      {msg.map((s,i)=><small key={i}>{s}</small>)}
    </div>
  }
  return <>
    <div className="actions folder-actions">
      {!item&&<><input placeholder="搜索宏或触发键" value={filter} onChange={e=>find(e.target.value)}/>
        <select aria-label="添加到宏" value={target?.id??''} onChange={e=>choose(e.target.value)}>{macros.map(i=><option value={i.id} key={i.id}>{i.name}</option>)}</select></>}
      <button disabled={!target} onClick={add}><Plus/>添加规则</button>
    </div>
    <div className="scroll">
      {list.filter(x=>(!item||x.it===item)&&(x.it.name+when(x.r)).toLowerCase().includes(filter.toLowerCase())).map(({it,r,key})=>
        <div className={'row tree '+(key===active?'active':'')} key={key}>
          <button className="grow" aria-label={(item?"":it.name+" · ")+when(r)} onClick={()=>{set(key);report([])}}>{!item&&it.name}　{eventLabel(r)}　<small>{describeStrategy(r,strategies)}</small></button>
          <button onClick={()=>update(it,r,{enabled:!r.enabled})}>{r.enabled?'已启用':'已停用'}</button>
        </div>)}
    </div>
    {current&&(sidebar?createPortal(details(current),sidebar):details(current))}
  </>
}
