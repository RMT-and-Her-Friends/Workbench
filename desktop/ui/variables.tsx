import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Trash2} from 'lucide-react'
import {type Context,type Library,type Item,type Step,type Variable,renameReferences} from './model'

const types:Record<string,string>={number:'整数',text:'文本',boolean:'布尔',point:'坐标',region:'区域',color:'颜色',image:'图片'}
export const defaults:Record<string,string>={number:'0',text:'',boolean:'false',point:'0,0',region:'0,0,1,1',color:'#000000',image:''}
const kind=(v:Variable)=>v.type??'number'
export function Variables({doc,edit,item,finish}:{
  doc:Library;item:Item;finish:()=>void;edit:(global:boolean,action:(d:Library)=>void|false,field?:string)=>void
}){
  const [global,scope]=useState(false)
  const [live,values]=useState<Record<string,unknown>>({})
  const [error,fail]=useState('')
  const [pending,confirm]=useState<{name:string;refs:string[]}>()
  const list=global?doc.globals:item.variables
  useEffect(()=>{
    if(!global)return
    let done=false
    const load=()=>invoke<typeof live>('global_values').then(v=>{if(!done)values(v)}).catch(()=>{if(!done)values({})})
    load()
    const timer=setInterval(load,1000)
    return ()=>{done=true;clearInterval(timer)}
  },[global])
  function update(i:number,patch:Partial<Variable>|null,replace?:string){
    fail('')
    confirm(undefined)
    edit(global,d=>{
      const rows=global?(d.globals??=[]):(d.items.find(it=>it.id===item.id)!.variables??=[])
      const v=rows[i]
      if(!v){
        let n=rows.length+1
        while(rows.some(r=>r.name==='变量'+n))n++
        rows.push({id:crypto.randomUUID(),name:'变量'+n,value:'0'})
        return
      }
      if(patch?.name!==undefined&&(!/^[\p{L}\p{N}_]+$/u.test(patch.name)||['当前轮次','全局'].includes(patch.name)||rows.some(r=>r!==v&&r.name===patch.name))){
        fail('名称无效或重复')
        return false
      }
      if(!patch||patch.name!==undefined||patch.type||patch.parameter===false||patch.output===false){
        const refs=renameReferences(d,global?null:item.id,v,patch?.name??replace)
        if(refs.length&&!patch?.name&&!replace){
          if(!patch)confirm({name:v.name,refs})
          else fail('请先处理引用 · '+refs.join('、'))
          return false
        }
      }
      if(patch){v.id??=v.name;Object.assign(v,patch)}
      else rows.splice(i,1)
    },patch?.value!==undefined&&!patch.type?'initial-'+global+'-'+i:undefined)
  }
  return <div className="history vars">
    <div className="actions">
      {['本宏','全局'].map((label,i)=><button key={label} className={global===!!i?'active':''} onClick={()=>{scope(!!i);fail('');confirm(undefined)}}>{label}</button>)}
      <button onClick={()=>update(list?.length??0,{})}>＋ 新建变量</button>
      {error&&<em>{error}</em>}
    </div>
    {list?.map((v,i)=><div key={String(global)+(v.id??v.name)} className="actions">
      <input key={v.name} aria-label="变量名" defaultValue={v.name} onKeyDown={e=>{if(e.key==='Escape')e.currentTarget.value=v.name;if(['Escape','Enter'].includes(e.key))e.currentTarget.blur()}} onBlur={e=>{if(e.target.value!==v.name){update(i,{name:e.target.value});e.target.value=v.name}}}/>
      <select aria-label="变量类型" value={kind(v)} onChange={e=>update(i,{type:e.target.value,value:defaults[e.target.value]})}>
        {Object.entries(types).map(([key,label])=><option key={key} value={key}>{label}</option>)}
      </select>
      <input aria-label="初始值" value={v.value} onBlur={finish} onChange={e=>update(i,{value:e.target.value})}/>
      {global?<><label><input type="checkbox" checked={!!v.persistent} onChange={e=>update(i,{persistent:e.target.checked})}/>持久化</label>
        <code>{JSON.stringify(live['全局.'+v.name])??'—'}</code></>:<>
        <label><input type="checkbox" checked={!!v.parameter} onChange={e=>update(i,{parameter:e.target.checked})}/>参数</label>
        <label><input type="checkbox" checked={!!v.output} onChange={e=>update(i,{output:e.target.checked})}/>返回</label></>}
      <button title="删除变量" onClick={()=>update(i,null)}><Trash2/></button>
      {pending?.name===v.name&&<form className="actions" onSubmit={e=>{
        e.preventDefault()
        const next=new FormData(e.currentTarget).get('replacement')
        if(next)update(i,null,String(next))
      }}>
        <small>引用位置 · {pending.refs.join('、')}</small>
        {v.output||v.parameter?<small>请先解除调用绑定</small>:
          list.some(row=>row!==v&&kind(row)===kind(v))?<><select required name="replacement" aria-label={'替换 '+v.name+' 的引用'} defaultValue="">
            <option value="" disabled>替换为…</option>
            {list.filter(row=>row!==v&&kind(row)===kind(v)).map(row=><option key={row.name}>{row.name}</option>)}
          </select><button>替换并删除</button></>:<small>请先新建同类型变量或移除引用</small>}
        <button type="button" onClick={()=>confirm(undefined)}>取消</button>
      </form>}
    </div>)}
  </div>
}
export function CallFields({doc,item,step,change}:Pick<Context,'doc'>&{item:Item;step:Step;change:(action:(s:Step)=>void)=>void}){
  if(step.kind==='return')return <small>立即结束本宏，返回变量表中勾选的返回值。</small>
  const choices=doc.items.filter(it=>it.kind==='macro'&&it.id!==item.id)
  const target=choices.find(it=>it.id===step.callee)
  const vars=[...item.variables??[],...(doc.globals??[]).map(v=>({...v,name:'全局.'+v.name}))]
  function bind(field:'bindings'|'outputs',id:string,value:string){
    change(s=>{const map=s[field]??={};if(value)map[id]=value;else delete map[id]})
  }
  return <>
    <label>目标宏<select value={step.callee??''} onChange={e=>change(s=>{s.callee=e.target.value;delete s.bindings;delete s.outputs})}>
      <option value="">选择目标宏</option>
      {choices.map(it=><option key={it.id} value={it.id}>{it.name}</option>)}
    </select></label>
    {step.kind!=='stop'&&target?.variables?.map(v=>{
      const id=v.id??v.name
      return <div key={id}>
        {v.parameter&&<label>传入 {v.name} · {types[kind(v)]}<input placeholder={'默认 '+v.value} value={step.bindings?.[id]??''} onChange={e=>bind('bindings',id,e.target.value)}/></label>}
        {step.kind==='call'&&v.output&&<label>接收 {v.name}<select value={step.outputs?.[id]??''} onChange={e=>bind('outputs',id,e.target.value)}>
          <option value="">不接收</option>
          {vars.filter(x=>kind(x)===kind(v)).map(x=><option key={x.name}>{x.name}</option>)}
        </select></label>}
      </div>
    })}
  </>
}
