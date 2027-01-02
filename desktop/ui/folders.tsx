import {QuickSettings} from './quick'
import {useState} from 'react'
import {createPortal} from 'react-dom'
import {ArrowDown,ArrowUp,Folder,Plus,Zap,Check} from 'lucide-react'
import {type Context,type Item,flatten} from './model'
import {root,changes,descendants,references,moveItems,copyItems,recycle,restore} from './content'
import {RunSettings} from './run'
import {triggerSummary} from './triggers'

type Props=Context&{item:Item;select:(id:string)=>void;create:(kind:'macro'|'folder')=>void;sidebar:HTMLElement|null}
export function Contents({doc,edit,item,select,create,sidebar}:Props){
  const parent=item.id===root.id?null:item.id
  const [quick,toggle]=useState(false)
  const [ids,pick]=useState<string[]>([])
  const [query,search]=useState('')
  const [action,set]=useState('')
  const [to,target]=useState(parent)
  const [anchor,remember]=useState('')
  const [result,report]=useState<{message:string;destination?:string}|null>(null)
  function path(id:string|null):string{
    const folder=doc.items.find(it=>it.id===id)
    return folder?path(folder.parent)+' / '+folder.name:root.name
  }
  const rows=doc.items.filter(it=>it.parent===parent&&it.name.toLowerCase().includes(query.toLowerCase()))
  const chosen=rows.filter(r=>ids.includes(r.id))
  const single=chosen.length===1?chosen[0]:undefined
  const all=descendants(doc.items,ids)
  const refs=references(doc.items,all)
  const reset=()=>{pick([]);set('');remember('');target(parent);report(null)}
  function selectAll(){
    reset()
    pick(rows.map(r=>r.id))
    remember(rows[0]?.id??'')
  }
  const trash=action==='回收站'
  function shift(delta:number){
    const neighbor=rows[rows.indexOf(single!)+delta]
    if(!neighbor)return
    edit(d=>{
      const a=d.items.findIndex(i=>i.id===single!.id),b=d.items.findIndex(i=>i.id===neighbor.id)
      ;[d.items[a],d.items[b]]=[d.items[b],d.items[a]]
    })
  }
  const affected=action==='移动'?changes(doc,ids,to):[]
  const settings=single??item
  const isRoot=settings.id===root.id
  return <>
    <div className="row"><h3>{trash?'回收站':item.name}</h3><div className="actions">
      {parent&&<button onClick={()=>{reset();toggle(!quick)}}>{quick?'返回内容':'快捷操作'}</button>}
      <button onClick={()=>{reset();toggle(false);set(trash?'':'回收站')}}>{trash?'返回内容':'回收站'}</button>
      {!trash&&<><button onClick={()=>create('folder')}>新建文件夹</button><button className="primary" onClick={()=>create('macro')}><Plus/>新建宏</button></>}
    </div></div>
    {result&&<div className="actions" role="status"><small>{result.message}</small>
      {result.destination&&<button onClick={()=>{reset();search('');select(result.destination!)}}>打开位置</button>}
    </div>}
    {quick?<QuickSettings item={item} doc={doc} edit={edit}/>:action==='回收站'?<div className="scroll">
      {!doc.trash?.length&&<small>回收站为空</small>}
      {doc.trash?.map(t=><div className="row" key={t.id}>{t.items.filter(it=>t.roots.includes(it.id)).map(it=>it.name).join('、')}
        <button onClick={()=>{
          const original=t.items.find(it=>t.roots.includes(it.id))?.parent
          const destination=doc.items.find(it=>it.id===original)?.id??null
          edit(d=>restore(d,t.id))
          reset();search('')
          report({message:'已恢复 '+t.items.length+' 项到 '+path(destination),destination:destination??root.id})
        }}>恢复 {t.items.length} 项</button></div>)}
    </div>:<>
      <div className="actions folder-actions">
        <input aria-label="搜索当前文件夹" value={query} placeholder="搜索当前文件夹" onChange={e=>{reset();search(e.target.value)}}/>
        {rows.length>1&&chosen.length<rows.length&&<button onClick={selectAll}>{query?'全选结果':'全选'}</button>}
        {!!chosen.length&&<>
          <small>已选 {chosen.length}</small>
          {single&&<><button onClick={()=>set('改名')}>重命名</button>
          {!query&&<><button title="上移" onClick={()=>shift(-1)}><ArrowUp/></button><button title="下移" onClick={()=>shift(1)}><ArrowDown/></button></>}</>}
          {['复制','移动','删除'].map(k=><button key={k} onClick={()=>{set(k);target(k==='移动'?item.parent:parent)}}>{k}</button>)}
          <button onClick={reset}>取消</button>
        </>}
      </div>
      {action==='改名'&&single&&<form key={single.id} onSubmit={e=>{
        e.preventDefault()
        const name=String(new FormData(e.currentTarget).get('name')).trim()
        if(!name)return
        edit(d=>d.items.find(i=>i.id===single.id)!.name=name)
        set('')
      }}><input name="name" required autoFocus defaultValue={single.name}/><button>确认改名</button></form>}
      {['移动','复制'].includes(action)&&<>
        <div className="actions"><select aria-label="目标文件夹" value={to??''} onChange={e=>target(e.target.value||null)}>
          <option value="">我的内容</option>
          {doc.items.filter(it=>it.kind==='folder'&&!all.has(it.id)).map(it=><option key={it.id} value={it.id}>{path(it.id)}</option>)}
        </select><button className="primary" disabled={action==='移动'&&to===parent} onClick={()=>{
          edit(d=>(action==='移动'?moveItems:copyItems)(d,ids,to))
          reset()
          report({message:'已'+action+' '+ids.length+' 项到 '+path(to),destination:to??root.id})
        }}>确认{action}</button></div>
        {action==='移动'&&<div className="history">{affected.length?affected.map((label,i)=><div key={i}>{label}</div>):'继承的设置值不变'}</div>}
        {action==='复制'&&<small>副本保留触发规则，共用按键可同时启动多个宏。</small>}
      </>}
      {action==='删除'&&<div className="row"><small>{refs.length?'影响引用 · '+refs.map(i=>i.name).join('、'):'可从回收站恢复'}</small>
        <button className="primary" onClick={()=>{edit(d=>recycle(d,ids));reset();report({message:'已移入回收站 · '+all.size+' 项'})}}>移入回收站 · {all.size} 项</button></div>}
      <div className="scroll content-list" onKeyDown={e=>{
        if(e.ctrlKey&&e.key.toLowerCase()==='a'){e.preventDefault();selectAll()}
        if(e.key==='Escape')reset()
      }}>
        {!rows.length&&<small>{query?'没有匹配内容':'文件夹为空'}</small>}
        {rows.map((it,i)=><button key={it.id} aria-pressed={ids.includes(it.id)} className={ids.includes(it.id)?'active':''} onClick={e=>{
          set('');report(null)
          const a=rows.findIndex(x=>x.id===anchor)
          if(e.shiftKey&&a>=0)pick(rows.slice(Math.min(a,i),Math.max(a,i)+1).map(x=>x.id))
          else{remember(it.id);pick(e.ctrlKey?ids.includes(it.id)?ids.filter(id=>id!==it.id):[...ids,it.id]:[it.id])}
        }} onDoubleClick={()=>select(it.id)} onKeyDown={e=>{if(e.key==='Enter')select(it.id)}}>
          {ids.includes(it.id)&&chosen.length>1?<Check/>:it.kind==='folder'?<Folder/>:<Zap/>}<span className="grow">{it.name}</span>
          <small>{triggerSummary(it)}</small><small>{it.kind==='macro'?flatten(it.steps).length+' 步':doc.items.filter(x=>x.parent===it.id).length+' 项'}</small>
        </button>)}
      </div>
    </>}
    {sidebar&&createPortal(<>
      <h3>{chosen.length>1?'选中 '+chosen.length+' 项':settings.name}</h3>
      {single&&<button onClick={()=>select(single.id)}>打开</button>}
      {!!refs.length&&<small>被引用 · {refs.map(i=>i.name).join('、')}</small>}
      {chosen.length<2&&!isRoot&&<button onClick={()=>edit(d=>d.items.find(it=>it.id===settings.id)!.enabled=settings.enabled===false)}>{settings.enabled===false?'启用自动触发':'停用自动触发'}</button>}
      {chosen.length<2&&<details className="settings" key={settings.id}><summary>{isRoot?'默认运行设置':'运行设置'}</summary>
        <RunSettings item={isRoot?{...root,...doc.defaults}:settings} doc={doc} change={apply=>edit(d=>{
          if(!isRoot)apply(d.items.find(it=>it.id===settings.id)!)
          else{
            const temp={...root,...d.defaults}
            apply(temp)
            const {id,name,kind,parent,steps,...values}=temp
            d.defaults=values
          }
        })}/>
      </details>}
    </>,sidebar)}
  </>
}
