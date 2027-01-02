import {Parameter} from './parameter'
import {outputs} from './system'
import {defaults} from './variables'
import {setParameter,inputType} from './model'
import {CoordinateFields,StepWindow} from './tools'
import {systems,inlineSystem} from './system'
import {Recorder} from './recorder'
import {inherited} from './model'
import {VisionFields} from './vision'
import {display} from './history'
import {Variables,CallFields} from './variables'
import type {Context,Library} from './model'
import {useEffect,useRef,useState} from 'react'
import {createPortal} from 'react-dom'
import {ChevronDown, ChevronRight, Plus, Redo2, Undo2, Trash2, LayoutGrid, Search, Copy, Clipboard, Scissors, Power, Group} from 'lucide-react'
import {invalid, locate,flatten,preparePaste,selectedRoots,groupSteps,moveSteps,removeSteps,put,type Place,type Item,type Step,type Variable} from './model'
import type {Instance} from './history'
import {Catalog,QuickAdd,catalog,newStep,stepLabel,kindId,type Kind} from './catalog'
import {guardSummary} from './model'
import {FlowFields,summary} from './flow'

let clipboard:{steps:Step[];variables:Variable[];owner:string}|undefined
type EditSnapshot={steps:Step[];added?:Variable[];variables?:ReturnType<typeof variableSnapshot>}
function variableSnapshot(doc:Library,item:Item,global:boolean){
  const items=global?doc.items.filter(i=>i.kind==='macro'):[item]
  return {global,globals:doc.globals,items:items.map(({id,steps,variables,pins})=>({id,steps,variables,pins}))}
}
let recent:Kind[]=[]
type Props=Context & {
  recovery?:{revision:number;steps:Step[]}
  record:(active:boolean)=>void
  item:Item
  previewValues:Record<string,number|string>
  instance?:Instance
  debug:React.ReactNode
  selected?:string
  update:(steps:Step[],selected?:string,variables?:Variable[])=>void
  sidebar:HTMLElement|null
  catalog:boolean
  browse:(visible:boolean)=>void
}
export function Editor({doc,edit,record,item,selected,update,instance,debug,sidebar,catalog:library,browse,previewValues,recovery}:Props){
  const [recording,startRecording]=useState<Place>()
  const [variables,toggle]=useState(false)
  const [multi,pick]=useState<string[]>([])
  const [folded,fold]=useState<string[]>([])
  const [query,search]=useState<string>()
  const [quick,offer]=useState<Place>()
  const [drop,preview]=useState<Place>()
  const [notice,tell]=useState('')
  const dragged=useRef<Set<string>|Kind|undefined>(undefined)
  const area=useRef<HTMLDivElement>(null)
  useEffect(()=>{
    if(clipboard)area.current?.focus({preventScroll:true})
  },[item.id])
  const active=locate(item.steps,selected)?.step
  const selection=new Set(multi.includes(selected??'')?multi:selected?[selected]:[])
  const all=flatten(item.steps)
  const roots=selectedRoots(item.steps,selection)
  const position:Place={id:selected,position:'after'}
  const undo=useRef<EditSnapshot[]>([])
  const redo=useRef<EditSnapshot[]>([])
  const group=useRef<string|undefined>(undefined)
  const visible=!!sidebar&&library
  function focus(){requestAnimationFrame(()=>area.current?.focus({preventScroll:true}))}
  function remember(snapshot:EditSnapshot,field?:string){
    if(!field||group.current!==field){
      undo.current.push(snapshot)
      if(undo.current.length>100)undo.current.shift()
    }
    group.current=field
    redo.current=[]
    pick([])
    tell('')
  }
  function editVariable(global:boolean,action:(d:Library)=>void|false,field?:string){
    edit(d=>{
      if(action(d)!==false)remember({steps:item.steps,variables:variableSnapshot(doc,item,global)},field)
    })
  }
  function commit(steps:Step[],next?:string,field?:string,added?:Variable[]){
    remember({steps:item.steps,added},field)
    update(steps,next,added?.length?[...item.variables??[],...added]:undefined)
  }
  function modify(action:(steps:Step[])=>void,next=selected,field?:string){
    const tree=structuredClone(item.steps)
    action(tree)
    commit(tree,next,field)
  }
  function restore(back:boolean){
    const value=(back?undo:redo).current.pop()
    if(!value)return
    group.current=undefined
    const {steps,added,variables}=value
    ;(back?redo:undo).current.push({steps:item.steps,added,variables:variables&&variableSnapshot(doc,item,variables.global)})
    pick([])
    tell('')
    if(variables){
      edit(d=>{
        if(variables.global)d.globals=variables.globals
        for(const before of variables.items){
          const macro=d.items.find(i=>i.id===before.id)
          if(macro)Object.assign(macro,before)
        }
      })
      return
    }
    const vars=item.variables??[]
    update(steps,locate(steps,selected)?.step.id,added?.length?
      back?vars.filter(v=>!added.some(a=>a.id===v.id)):[...vars,...added]:undefined)
  }
  function insert(kind:Kind,at=position){
    const step=newStep(kind)
    recent=[kind,...recent.filter(k=>kindId(k)!==kindId(kind))]
    modify(steps=>put(steps,at,[step]),step.id)
    if(at.position==='inside')fold(folded.filter(id=>id!==at.id))
    offer(undefined)
    focus()
  }
  function remove(){
    if(selection.size)modify(t=>removeSteps(t,selection),'')
  }
  function copy(cut:boolean,steps=roots){
    if(!steps.length)return
    clipboard=structuredClone({steps,variables:item.variables??[],owner:item.id})
    if(cut)remove()
    tell((cut?'已剪切 ':'已复制 ')+steps.length+' 项')
  }
  function paste(){
    if(!clipboard)return
    const {nodes,added,reused}=preparePaste(clipboard.steps,clipboard.owner===item.id?[]:clipboard.variables,item.variables??[])
    const tree=structuredClone(item.steps)
    put(tree,position,nodes)
    commit(tree,nodes.at(-1)!.id,undefined,added)
    tell(['已粘贴 '+nodes.length+' 项',added.length&&'新增变量 '+added.map(v=>v.name).join('、'),reused.length&&'沿用本宏变量 '+reused.join('、')].filter(Boolean).join(' · '))
    focus()
  }
  function wrap(){
    const result=groupSteps(item.steps,selection)
    if(!result)return tell('请选择同一层的连续指令')
    commit(result.tree,result.id)
  }
  function choose(e:React.MouseEvent,id:string){
    const next=new Set(selection)
    if(e.shiftKey&&selected){
      const ids=all.map(s=>s.id)
      const i=ids.indexOf(selected),j=ids.indexOf(id)
      pick(ids.slice(Math.min(i,j),Math.max(i,j)+1))
      update(item.steps,id)
    }else if(e.ctrlKey){
      if(next.has(id))next.delete(id);else next.add(id)
      pick([...next]); update(item.steps,[...next].at(-1))
    }else{pick([]);update(item.steps,id)}
    focus()
  }
  function destination(e:React.DragEvent,s:Step):Place{
    const box=e.currentTarget.getBoundingClientRect()
    const y=(e.clientY-box.top)/box.height
    return {id:s.id,position:s.children&&y>.27&&y<.73?'inside':y<.5?'before':'after'}
  }
  function receive(e:React.DragEvent,at:Place){
    e.preventDefault()
    const source=dragged.current
    dragged.current=undefined
    preview(undefined)
    if(!source)return
    if(!(source instanceof Set))return insert(source,at)
    const moved=moveSteps(item.steps,source,at)
    if(!moved)return tell('不能移动到自身或自己的子步骤')
    if(at.position==='inside')fold(folded.filter(id=>id!==at.id))
    commit(moved,[...source].at(-1))
  }
  const vars=[...item.variables??[],...(doc.globals??[]).map(v=>({...v,name:'全局.'+v.name}))]
  const outputType=active&&(active.kind==='extension'?active.outputType:({...outputs,set:'number',findImage:'point',findColor:'point',ocr:'text',capture:'image'} as Record<string,string>)[active.kind])
  function addOutput(step:Step,type:string){
    let n=1
    const base=stepLabel(step)+'结果'
    while(vars.some(v=>v.name===base+n))n++
    editVariable(false,d=>{
      const it=d.items.find(i=>i.id===item.id)!
      const name=base+n
      ;(it.variables??=[]).push({id:crypto.randomUUID(),name,type,value:defaults[type]})
      locate(it.steps,step.id)!.step.variable=name
    })
  }
  function editField(s:Step,name:'value'|'note'='value'){
    const field=s.id+name
    return <Parameter key={field} step={s} note={name==='note'} vars={vars} finish={()=>group.current=undefined}
      undo={()=>{if(group.current===field)restore(true)}} apply={text=>modify(tree=>{
        const step=locate(tree,s.id)!.step
        if(name==='value'&&inputType(step,vars))setParameter(step,text)
        else step[name]=text
      },s.id,field)}/>
  }
  function popup(at:Place){return <QuickAdd recent={recent} cancel={()=>offer(undefined)} add={k=>insert(k,at)}/>}
  function slot(at:Place,depth:number,label:string){
    return <div className="slot" style={{marginLeft:56+depth*18}}>
      <button className="inside" onDragOver={e=>{if(dragged.current)e.preventDefault()}} onDrop={e=>receive(e,at)} onClick={()=>offer(at)}><Plus/>{label}内添加</button>
      {quick?.position==='inside'&&quick.id===at.id&&quick.branch===at.branch&&popup(at)}
    </div>
  }
  function render(steps:Step[],depth:number):React.ReactNode{
    return steps.map(s=>{
      const n=all.indexOf(s)+1
      const {icon:Icon}=catalog[s.kind]
      const label=stepLabel(s)
      const closed=folded.includes(s.id)
      const hit=query&&[s.value,label,s.note,s.instruction].join(' ').toLowerCase().includes(query.toLowerCase())
      const at:Place={id:s.id,position:'inside'}
      const after:Place={id:s.id,position:'after'}
      const classes=['step',selection.has(s.id)&&'chosen',instance?.debug&&instance.current?.id===s.id&&'current',s.disabled&&'off',hit&&'hit',drop?.id===s.id&&'drop-'+drop.position].filter(Boolean).join(' ')
      return <div key={s.id}>
        <div id={'step-'+s.id} className={classes} draggable
          onDragStart={e=>{dragged.current=selection.has(s.id)?selection:new Set([s.id]);e.dataTransfer.setData('text/plain',label)}}
          onDragEnd={()=>{dragged.current=undefined;preview(undefined)}}
          onDragOver={e=>{if(dragged.current){e.preventDefault();preview(destination(e,s))}}}
          onDrop={e=>receive(e,destination(e,s))}
          onClick={e=>choose(e,s.id)} onDoubleClick={()=>browse(false)}
          onContextMenu={e=>{e.preventDefault();offer(after)}}>
          <button className={'line '+(s.breakpoint?'break':'')} title="切换断点" aria-pressed={!!s.breakpoint}
            onClick={e=>{e.stopPropagation();modify(tree=>locate(tree,s.id)!.step.breakpoint=!s.breakpoint,s.id)}}>{String(n).padStart(2,'0')}</button>
          <div className="indentation" style={{marginLeft:depth*18}}>
            {s.children&&<button title={closed?'展开':'折叠'} onClick={e=>{e.stopPropagation();fold(closed?folded.filter(id=>id!==s.id):[...folded,s.id])}}>{closed?<ChevronRight/>:<ChevronDown/>}</button>}
            <Icon/>
          </div>
          <strong>{summary(s)??label}</strong>
          {s.kind==='set'&&<span className="computed">${s.variable||'未选择'} =</span>}
          {s.invert&&<small>反转</small>}
          {s.guard?<span className="computed">{guardSummary(s.guard)}</span>:systems.includes(s.kind)&&!inlineSystem(s)?<small>{s.variable&&'→ '+s.variable}</small>:['capture','findImage','findColor','ocr','extension'].includes(s.kind)?<span className="computed">→ {s.variable??'选择输出'}</span>:['call','trigger','stop'].includes(s.kind)?<span>{doc.items.find(it=>it.id===s.callee)?.name??'选择目标宏'}</span>:!['break','continue','return'].includes(s.kind)&&s.mode!=='forever'&&editField(s)}
          {!s.guard&&previewValues[s.id]!=null&&<span className="computed">→ {previewValues[s.id]}</span>}
          {s.kind==='wait'?'ms':s.kind==='loop'&&(s.mode??'times')==='times'?'次':''}{invalid(s)&&<em>参数无效</em>}
          {closed&&<small>{s.children?.length} 条</small>}
          {s.note&&<span className="note">{s.note}</span>}
          {instance?.debug&&instance.last[s.id]&&<small className="outcome">→ {display(instance.last[s.id].value)} · {instance.last[s.id].elapsed} ms</small>}
          <div className="row-buttons">
            <button title="复制指令" onClick={e=>{e.stopPropagation();copy(false,[s])}}><Copy/></button>
            <button title="在之后插入" onClick={e=>{e.stopPropagation();offer(after)}}><Plus/></button>
            <button title="删除步骤" onClick={e=>{e.stopPropagation();modify(tree=>removeSteps(tree,new Set([s.id])),'')}}><Trash2/></button>
          </div>
        </div>
        {s.children&&!closed&&<div className="branch" style={{'--depth':depth} as React.CSSProperties}>
          {s.kind==='if'&&<div className="branch-label">条件成立</div>}
          {render(s.children,depth+1)}
          {slot(at,depth,s.kind==='loop'?'循环':s.kind==='if'?'分支':'分组')}
          {s.alternates?.map(branch=><div key={branch.id}>
            <div className="branch-label">{branch.kind==='else'?'否则':'否则如果 '+(branch.invert?'反转 ':'')+(branch.guard?guardSummary(branch.guard):branch.value)}</div>
            {render(branch.children,depth+1)}
            {slot({...at,branch:branch.id},depth,'分支')}
          </div>)}
        </div>}
        {quick?.id===s.id&&quick.position==='after'&&popup(after)}
      </div>
    })
  }
  if(recording)return <Recorder after={all.findIndex(s=>s.id===recording.id)+1} defaults={doc.recording} target={inherited(doc,item,'target').value as Item['target']} finish={steps=>{
    if(steps?.length)modify(t=>put(t,recording,steps),steps.at(-1)?.id)
    startRecording(undefined);record(false)
  }}/>
  return <>
    <div className="actions">
      <button aria-pressed={visible} onClick={()=>browse(!visible)}><LayoutGrid/>指令库</button>
      <button title="快速添加 (Insert)" onClick={()=>offer(position)}><Plus/></button>
      <button disabled={!!instance} onClick={()=>{record(true);startRecording(position)}}>录制</button>
      <button onClick={()=>toggle(!variables)}>变量</button>
      {clipboard&&selection.size<2&&<button title="粘贴指令" onClick={paste}><Clipboard/>粘贴</button>}
      <button title="撤销" disabled={!undo.current.length} onClick={()=>restore(true)}><Undo2/></button>
      <button title="重做" disabled={!redo.current.length} onClick={()=>restore(false)}><Redo2/></button>
      <button title="查找指令" onClick={()=>search(query===undefined?'':undefined)}><Search/></button>
      {debug}
      {recovery&&<button title={`恢复修订 ${recovery.revision} 的全部指令，保留当前设置，可撤销`} onClick={()=>{
        commit(recovery.steps,locate(recovery.steps,selected)?.step.id??recovery.steps[0]?.id)
        tell('已恢复上次有效指令，可撤销')
      }}>恢复上次有效指令</button>}
    </div>
    {query!==undefined&&<input autoFocus placeholder="查找指令、参数或备注" value={query} onChange={e=>search(e.target.value)}
      onKeyDown={e=>{if(e.key==='Escape')search(undefined);if(e.key==='Enter')area.current?.querySelector('.hit')?.scrollIntoView({block:'center'})}}/>}
    {selection.size>1&&<div className="actions">
      已选 {selection.size} 项
      <button title="剪切" onClick={()=>copy(true)}><Scissors/></button>
      <button title="复制" onClick={()=>copy(false)}><Copy/></button>
      <button title="粘贴" onClick={paste}><Clipboard/></button>
      <button title="分组" onClick={wrap}><Group/></button>
      <button title="批量启停" onClick={()=>modify(tree=>{for(const s of selectedRoots(tree,selection))s.disabled=!roots.every(r=>r.disabled)})}><Power/></button>
      <button title="批量删除" onClick={remove}><Trash2/></button>
    </div>}
    {notice&&<small role="status">{notice}</small>}
    {variables&&<Variables doc={doc} edit={editVariable} item={item} finish={()=>group.current=undefined}/>}

    <div className="scroll steps" ref={area} tabIndex={0} aria-label="指令列表" onKeyDown={e=>{
      if(e.target instanceof HTMLInputElement||e.nativeEvent.isComposing)return
      const key=e.key.toLowerCase()
      if(e.ctrlKey){
        if(key==='c')copy(false)
        else if(key==='x')copy(true)
        else if(key==='v')paste()
        else if(key==='g')wrap()
        else if(key==='z'||key==='y')restore(key==='z'&&!e.shiftKey)
        else if(key==='a'){pick(all.map(s=>s.id));update(item.steps,all.at(-1)?.id)}
        else if(key==='f')search('')
        else return
      }else if(key==='delete')remove()
      else if(key==='/'||key==='insert')offer(position)
      else if(key==='escape'){pick([]);offer(undefined);update(item.steps)}
      else return
      e.preventDefault()
    }}>
      {render(item.steps,0)}
      <button className="inside" onClick={()=>offer({position:'after'})}
        onDragOver={e=>{if(dragged.current)e.preventDefault()}} onDrop={e=>receive(e,{position:'after'})}><Plus/>在末尾添加</button>
      {quick&&!quick.id&&popup(quick)}
    </div>
    {sidebar&&createPortal(<>
      <Catalog visible={visible} cancel={()=>browse(false)} add={k=>insert(k)} drag={source=>{dragged.current=source;if(!source)preview(undefined)}}/>
      {!visible&&active&&<>
        <h3>{stepLabel(active)}</h3>
        {['capture','findImage','findColor','ocr','extension'].includes(active.kind)?<VisionFields key={active.id} item={item} doc={doc} step={active} change={patch=>modify(t=>Object.assign(locate(t,active.id)!.step,patch))}/>:['call','trigger','stop','return'].includes(active.kind)?<CallFields doc={doc} item={item} step={active} change={action=>modify(t=>action(locate(t,active.id)!.step))}/>:<FlowFields item={{...item,variables:[...item.variables??[],...(doc.globals??[]).map(v=>({...v,name:'全局.'+v.name}))]}} step={active} field={editField(active)} change={action=>modify(t=>action(locate(t,active.id)!.step))}/>}
        {['click','drag','scroll','move'].includes(active.kind)&&<CoordinateFields item={item} doc={doc} step={active} patch={patch=>modify(t=>Object.assign(locate(t,active.id)!.step,patch))}/>}
        <StepWindow item={item} step={active} patch={target=>modify(t=>{const s=locate(t,active.id)!.step;if(target===undefined)delete s.target;else s.target=target})}/>
        {outputType&&<button onClick={()=>addOutput(active,outputType)}>＋ 新建结果变量</button>}
        {!active.guard&&inputType(active,vars)&&<details><summary>引用变量</summary>
          <select aria-label="引用变量" value={active.value.startsWith('$')?active.value:''} onChange={e=>modify(t=>setParameter(locate(t,active.id)!.step,e.target.value))}>
            <option value="">固定值</option>
            {vars.filter(v=>(v.type??'number')===inputType(active,vars)).map(v=><option key={v.name} value={'$'+v.name}>{v.name}</option>)}
          </select>
        </details>}
        <details><summary>备注</summary>{editField(active,'note')}</details>
        <button onClick={()=>modify(t=>locate(t,active.id)!.step.disabled=!active.disabled)}><Power/>{active.disabled?'启用指令':'禁用指令'}</button>
        <button onClick={()=>update(item.steps)}>返回宏属性</button>
      </>}
    </>,sidebar)}
  </>
}
