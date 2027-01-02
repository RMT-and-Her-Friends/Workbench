import {invoke} from '@tauri-apps/api/core'
import {useEffect,useState} from 'react'
import type {Item,Rule,StrategyAction} from './model'

type Entry={id:string;label:string;device?:boolean}
type Catalog={entries:Entry[];errors:string[]}
const builtins:Entry[]=[
  {id:'press',label:'启动'},{id:'hold',label:'按住运行',device:true},{id:'toggle',label:'切换运行'},
  {id:'stop',label:'停止运行'},{id:'pause',label:'暂停运行'},{id:'resume',label:'恢复运行'},
  {id:'togglePause',label:'切换暂停'},{id:'restart',label:'重新运行'},
  {id:'holdPause',label:'按住暂停',device:true},{id:'holdResume',label:'按住恢复',device:true},
  {id:'count',label:'执行指定次数'},{id:'continuous',label:'持续执行'}
]
export function useStrategies(){
  const [catalog,set]=useState<Catalog>({entries:builtins,errors:[]})
  useEffect(()=>{invoke<Catalog>('strategy_catalog').then(c=>set({...c,entries:[...builtins,...c.entries]}))
    .catch(e=>set({entries:builtins,errors:[String(e)]}))},[])
  return catalog
}
function rows(rule:Rule):StrategyAction[]{
  return rule.actions??[rule.action==='release'?{kind:'press',release:true}:{kind:rule.action??'press'}]
}
export function describeStrategy(rule:Rule,catalog:Catalog){
  return rows(rule).map(a=>{
    const name=catalog.entries.find(e=>e.id===a.kind)?.label??a.kind
    return (a.release?'松开':rule.kind==='device'&&a.kind==='press'?'按下':'')+(a.kind==='count'?a.count+' 次':name)
  }).join(' · ')
}
type Props={rule:Rule;catalog:Catalog;owner:string;macros:Item[];patch:(p:Partial<Rule>)=>void}
export function Strategies({rule,catalog,owner,macros,patch}:Props){
  const steps=rows(rule)
  const device=rule.kind==='device'
  function save(actions:StrategyAction[]){
    patch({actions,action:'press',enabled:false,gesture:rule.gesture==='repeat'&&actions.some(a=>a.kind!=='press'||a.release)?'normal':rule.gesture})
  }
  function move(i:number,offset:number){
    const next=steps.slice()
    next.splice(i+offset,0,...next.splice(i,1))
    save(next)
  }
  return <>
    <h3>执行策略</h3>
    {steps.map((a,i)=>{
      const replace=(value:StrategyAction)=>save(steps.map((s,j)=>i===j?value:s))
      const entry=catalog.entries.find(e=>e.id===a.kind)
      const incompatible=!device&&(a.release||entry?.device)
      const missing=a.target&&!macros.some(m=>m.id===a.target)
      return <div className="guard-node" key={i}>
        <div className="guard-line">
          <small>动作 {i+1}</small>
          {device&&<select aria-label={'动作时机 '+(i+1)} value={a.release?'up':'down'} disabled={entry?.device}
            onChange={e=>replace({...a,release:e.target.value==='up'})}>
            <option value="down">按下</option><option value="up">松开</option>
          </select>}
          {steps.length>1&&<>
            <button title="上移" disabled={!i} onClick={()=>move(i,-1)}>↑</button>
            <button title="下移" disabled={i===steps.length-1} onClick={()=>move(i,1)}>↓</button>
            <button title="移除动作" onClick={()=>save(steps.filter((_,j)=>i!==j))}>×</button>
          </>}
        </div>
        <select aria-label={'执行策略 '+(i+1)} value={a.kind} onChange={e=>{
          const kind=e.target.value
          replace({kind,target:a.target,release:device&&a.release,count:kind==='count'?2:undefined})
        }}>
          {incompatible&&<option value={a.kind}>仅支持设备事件，请重选</option>}
          {!entry&&<option value={a.kind}>缺少插件 · {a.kind}</option>}
          {catalog.entries.filter(e=>(!incompatible||e.id!==a.kind)&&(!e.device||device&&!a.release)).map(e=><option key={e.id} value={e.id}>{e.label}</option>)}
        </select>
        <select aria-label={'目标宏 '+(i+1)} value={a.target??''} onChange={e=>replace({...a,target:e.target.value||undefined})}>
          <option value="">当前宏</option>
          {missing&&<option value={a.target}>目标宏不存在</option>}
          {macros.filter(m=>m.id!==owner).map(m=><option key={m.id} value={m.id}>{m.name}</option>)}
        </select>
        {a.kind==='count'&&<label>执行次数<input type="number" min={1} max={1000000} value={a.count||''}
          onChange={e=>replace({...a,count:Math.min(1000000,Math.max(0,Math.trunc(+e.target.value)))})}/></label>}
        {a.kind==='continuous'&&<small>沿用运行间隔和最长时间，请保留停止入口。</small>}
        {a.kind==='holdResume'&&<small>按下恢复已有实例，松开再次暂停。</small>}
      </div>
    })}
    <div className="actions">
      <button onClick={()=>save([...steps,{kind:'press'}])}>＋ 添加动作</button>
      {device&&<button onClick={()=>save([...steps,{kind:'press',release:true}])}>＋ 松开动作</button>}
    </div>
    <small>同阶段按列表顺序发出动作，不等待宏结束。修改策略后需重新启用规则。</small>
    {catalog.errors.map(e=><em key={e}>{e}</em>)}
  </>
}
