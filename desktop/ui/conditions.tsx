import {invoke} from '@tauri-apps/api/core'
import {useEffect,useState} from 'react'
import type {Guard} from './model'
import './conditions.css'

type Spec={id:string;label:string;event?:boolean;hint?:string;options?:string[];min?:number;max?:number}
type Catalog={entries:Spec[];errors:string[]}
let pending:Promise<Catalog>|undefined
export function useCatalog(){
  const [catalog,set]=useState<Catalog>({entries:[],errors:[]})
  useEffect(()=>{
    pending??=invoke<Catalog>('condition_catalog')
    pending.then(set).catch(e=>set({entries:[],errors:[String(e)]}))
  },[])
  return catalog
}
export function Argument({spec,value,update}:{spec:Spec;value?:string;update:(s:string)=>void}){
  if(!spec.hint)return null
  if(spec.options)return <select aria-label={spec.hint} value={value??''} onChange={e=>update(e.target.value)}>
    <option value="">请选择{spec.hint}</option>{spec.options.map(o=><option key={o}>{o}</option>)}
  </select>
  return <input aria-label={spec.label} type={spec.min===undefined?'text':'number'} min={spec.min} max={spec.max}
    placeholder={spec.hint} value={value??''} onChange={e=>update(e.target.value)}/>
}
export const group=(expression?:string):Guard=>({kind:'all',children:[{kind:'expression',value:expression??''}]})
type Props={node?:Guard;change:(n?:Guard)=>void;expression?:string;required?:boolean}
export function GuardEditor({node,change,expression,required}:Props){
  const {entries,errors}=useCatalog()
  const [error,fail]=useState('')
  async function image(file:File,n:Guard,replace:(v:Guard)=>void){
    try{
      const bitmap=await createImageBitmap(file)
      const canvas=document.createElement('canvas')
      canvas.width=bitmap.width;canvas.height=bitmap.height
      canvas.getContext('2d')!.drawImage(bitmap,0,0);bitmap.close()
      const value=await invoke<string>('import_image',{data:canvas.toDataURL().split(',')[1]})
      replace({...n,value});fail('')
    }catch(e){fail(String(e))}
  }
  function render(n:Guard,replace:(v:Guard)=>void,remove:(()=>void)|undefined,depth:number):React.ReactNode{
    const children=n.children??[]
    const isGroup=n.kind==='all'||n.kind==='any'
    const spec=entries.find(e=>!e.event&&e.id===n.kind)
    const patch=(p:Partial<Guard>)=>replace({...n,...p})
    return <div className="guard-node">
      <div className="guard-line">
        {isGroup?<select aria-label="条件组合" value={n.kind} onChange={e=>patch({kind:e.target.value})}>
          <option value="all">全部满足</option><option value="any">任一满足</option>
        </select>:<select aria-label="条件类型" value={n.kind} onChange={e=>replace({kind:e.target.value,not:n.not})}>
          {!spec&&<option value={n.kind}>{n.kind}</option>}
          {entries.filter(e=>!e.event).map(e=><option key={e.id} value={e.id}>{e.label}</option>)}
        </select>}
        <button type="button" aria-pressed={!!n.not} onClick={()=>patch({not:!n.not})}>{n.not?'已取反':'取反'}</button>
        {remove&&<button type="button" aria-label="移除条件" onClick={remove}>×</button>}
      </div>
      {isGroup?<>{children.map((child,i)=><div key={i}>{render(child,v=>patch({children:children.map((c,j)=>i===j?v:c)}),
        children.length>1?()=>patch({children:children.filter((_,j)=>i!==j)}):undefined,depth+1)}</div>)}
        <div className="guard-line">
          <button onClick={()=>patch({children:[...children,{kind:'expression'}]})}>＋ 条件</button>
          {depth<11&&<button onClick={()=>patch({children:[...children,group()]})}>＋ 条件组</button>}
        </div>
      </>:spec?<Argument spec={spec} value={n.value} update={value=>patch({value})}/>:entries.length>0&&<em>缺少插件 · {n.kind}</em>}
      {n.kind==='findImage'&&<>
        <input aria-label="选择模板图片" type="file" accept="image/*" onChange={e=>{const f=e.target.files?.[0];if(f)void image(f,n,replace)}}/>
        <label>相似度 %<input type="number" min={1} max={100} value={n.similarity??95} onChange={e=>patch({similarity:+e.target.value})}/></label>
      </>}
      {n.kind==='findColor'&&<label>容差<input type="number" min={0} max={255} value={n.tolerance??0} onChange={e=>patch({tolerance:+e.target.value})}/></label>}
      {['findColor','findImage'].includes(n.kind)&&<input aria-label="匹配区域" placeholder="整个目标窗口或 x,y,宽,高" value={n.region??''} onChange={e=>patch({region:e.target.value})}/>}
    </div>
  }
  return <div className="guards">
    {node?render(node,change,required?undefined:()=>change(undefined),0):<button onClick={()=>change(group(expression))}>{expression!==undefined?'转为组合条件':'＋ 添加生效条件'}</button>}
    {node&&expression!==undefined&&<small>移除整组将恢复原表达式</small>}
    {errors.map(e=><em key={e}>{e}</em>)}{error&&<em>{error}</em>}
  </div>
}
