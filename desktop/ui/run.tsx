import {Triggers} from './triggers'
import {display} from './history'
import type {Context} from './model'
import { useEffect, useState } from 'react'
import { Play, RefreshCw, Square } from 'lucide-react'
import { invoke } from '@tauri-apps/api/core'
import {HistoryPanel,Values,type RecordRow,type Instance} from './history'
import {Editor} from './editor'
import {createPortal} from 'react-dom'
import { inherited,type Library,type Settings,invalid, locate, type Item, type Step, type Target } from './model'

export function TargetPicker({item,change}:{item:Item;change:(target?:Target)=>void}){
  const [query,filter]=useState('')
  const [windows,set]=useState<Target[]>([])
  const [error,fail]=useState('')
  const refresh=()=>{invoke<Target[]>('windows_list').then(list=>{set(list);fail('')}).catch(e=>fail(String(e)))}
  useEffect(refresh,[])
  const hits=windows.filter(w=>[w.title,w.process,w.class].join(" ").toLowerCase().includes(query.trim().toLowerCase()))
  const selected=windows.findIndex(w=>w.title===item.target?.title&&w.process===item.target.process&&w.class===item.target.class)
  return <>
    <div className="row">后台目标窗口<div className="actions"><button onClick={async()=>{
      try{
        const target=await invoke<Target|null>('desktop_pick',{mode:'window',target:null})
        if(target){change(target);filter('');refresh()}
      }catch(e){fail(String(e))}
    }}>拾取窗口</button><button title="刷新窗口" onClick={refresh}><RefreshCw/></button></div></div>
    <input aria-label="搜索目标窗口" type="search" placeholder="搜索标题、进程或窗口类" value={query} onChange={e=>filter(e.target.value)}/>
    {query.trim()&&hits.length===1&&<button onClick={()=>{
      const {title,process,class:cls}=hits[0]
      change({title,process,class:cls});filter('')
    }}>绑定唯一匹配窗口</button>}
    <select aria-label="后台目标窗口" value={selected} onChange={e=>{
      const w=windows[Number(e.target.value)]
      change(w&&{title:w.title,process:w.process,class:w.class})
    }}>
      <option value="-1">{item.target?item.target.title+'（未找到）':'选择窗口'}</option>
      {windows.map((w,i)=>(selected===i||hits.includes(w))&&<option key={i} value={i}>{w.title} · {w.process}</option>)}
    </select>
    {error&&<em>{error}</em>}
  </>
}


const pages=['编辑','触发','运行设置','运行记录'] as const
type Props=Context & {
  item:Item
  save:()=>Promise<number|null>
  sidebar:HTMLElement|null
  reveal:()=>void
  selected?:string
  update:(steps:Step[],selected?:string,variables?:Item['variables'])=>void
  change:(action:(it:Item)=>void)=>void
}

export function Macro({doc,edit,item,save,sidebar,reveal,selected,update,change}:Props){
  const [page,go]=useState<typeof pages[number]>('编辑')
  const [instance,setRun]=useState<Instance>()
  const run=instance?.run
  const [pending,setPending]=useState(false)
  const [inspection,inspect]=useState<{preview:Record<string,number|string>;error?:string;recovery?:{revision:number;steps:Step[]};source?:Step[]}>({preview:{}})
  useEffect(()=>{
    let live=true
    const timer=setTimeout(()=>invoke<typeof inspection>('inspect_macro',{item,globals:doc.globals,items:doc.items,defaults:doc.defaults}).then(v=>{
      if(live)inspect({...v,source:item.steps})
    }).catch(e=>{if(live)fail(String(e))}),80)
    return ()=>{live=false;clearTimeout(timer)}
  },[item,doc])
  const [error,fail]=useState('')
  const [recording,record]=useState(false)
  const [catalog,browse]=useState(false)
  const step=locate(item.steps,selected)?.step
  const [previous,remember]=useState<Instance['current']>(null)
  useEffect(()=>{
    let live=true
    let timer:number
    let last:Instance|undefined
    async function poll(){
      try{
        const next=(await invoke<Record<string,Instance>>('runs'))[item.id]
        if(!live)return
        if(next?.run!==last?.run)remember(null)
        else if(next?.current?.path!==last?.current?.path)remember(last?.current??null)
        last=next
        setRun(next)
      }catch(e){if(live)fail(String(e))}
      finally{if(live)timer=window.setTimeout(poll,last?100:180)}
    }
    void poll()
    return ()=>{live=false;clearTimeout(timer)}
  },[item.id])
  async function start(debug=false){
    setPending(true)
    fail('')
    try{
      const revision=await save()
      if(revision==null)return
      const result=await invoke<RecordRow>('start_macro',{id:item.id,revision,debug})
      if(result.status==='unknown')fail('结果未知，请核对目标后再操作 · '+result.details.error)
      else if(result.status==='ignored')fail('运行完成，有步骤已忽略超时，请查看运行记录')
      else if(result.status==='failed')fail(result.details.error??'执行失败')
    }catch(e){fail(String(e))}
    finally{setPending(false)}
  }
  const blocked=recording||pending||!item.steps.length||!!inspection.error||item.steps.some(s=>!s.disabled&&invalid(s))
  const current=instance?.debug?instance.current:null
  const pins=item.pins??[]
  const hotkey=<><label htmlFor="hotkey">按下执行</label>
    <select id="hotkey" value={item.hotkey??''} onChange={e=>change(it=>it.hotkey=e.target.value)}>
      <option value="">仅手动</option>
      {Array.from({length:12},(_,i)=><option key={i}>F{i+1}</option>)}
    </select>
    <button onClick={()=>change(it=>{
      if(!it.hotkey)return
      ;(it.rules??=[]).push({id:crypto.randomUUID(),kind:'device',enabled:true,button:it.hotkey,action:'press',gesture:'normal'})
      delete it.hotkey
    })}>转为设备规则</button></>
  const settings=<RunSettings item={item} doc={doc} change={change} compact={page!=='运行设置'}/>
  return <>
    <div className="row runbar">
      <div className="actions">{pages.map(p=><button key={p} disabled={recording} aria-pressed={page===p} onClick={()=>go(p)}>{p}</button>)}</div>
      {run&&<div className="actions">
        {instance?.heldPause&&<small>按住暂停中</small>}
        {instance?.unfocused&&<small>等待目标窗口聚焦</small>}
        <button onClick={()=>invoke('pause_macro',{run,paused:!instance?.manual}).catch(e=>fail(String(e)))}>{instance?.manual?'恢复运行':'暂停运行'}</button>
      </div>}
      {run?<button onClick={()=>invoke('stop_macro',{run}).catch(e=>fail(String(e)))}><Square/>停止</button>:
        <button className="primary" disabled={blocked} onClick={()=>start()}><Play/>试运行</button>}
    </div>
    {(error||item.steps.length>0&&inspection.error)&&<em>{error||inspection.error}</em>}
    {instance?.paused&&<div className="actions">
      断点暂停　步骤 {current?.path}　参数 {display(current?.value)}
      {[true,false].map(single=><button key={String(single)} onClick={()=>invoke('debug_control',{run,single}).catch(e=>fail(String(e)))}>{single?'单步':'继续'}</button>)}
    </div>}
    <div className="editor" hidden={page!=='编辑'}>
      <Editor recovery={inspection.source===item.steps?inspection.recovery:undefined} record={record} doc={doc} edit={edit} item={item} previewValues={inspection.preview} sidebar={page==='编辑'&&!current?sidebar:null} catalog={catalog} browse={show=>{if(show)reveal();browse(show)}} selected={selected} update={update} instance={instance}
        debug={!run&&<button disabled={blocked} onClick={()=>start(true)}>调试</button>}/>
    </div>
    {page==='触发'&&<>
      <div className="row"><h3>触发规则</h3><button onClick={()=>change(i=>i.enabled=i.enabled===false)}>{item.enabled===false?'启用自动触发':'停用自动触发'}</button></div>
      {item.hotkey&&hotkey}
      <Triggers save={save} doc={doc} item={item} edit={edit} sidebar={sidebar}/>
    </>}
    {page==='运行设置'&&<div className="settings scroll"><h3>运行设置</h3>{settings}</div>}
    {page==='运行记录'&&<HistoryPanel item={item} version={String(run)+pending} jump={id=>{
      update(item.steps,id);go('编辑')
      requestAnimationFrame(()=>document.getElementById('step-'+id)?.scrollIntoView({block:'nearest'}))
    }}/>}
    {sidebar&&!recording&&page!=='触发'&&createPortal(current?<><h3>调试 · {current.path}</h3>
      <div>输入参数　{display(current.value)}</div>
      <Values entry={current} previous={previous??undefined} pins={pins} toggle={name=>change(it=>{
        it.pins=pins.includes(name)?pins.filter(p=>p!==name):[...pins,name]
      })}/>
    </>:page==='编辑'&&(step||catalog)?null:<>
      <h3>宏属性</h3>
      <label>名称<input value={item.name} onChange={e=>change(it=>it.name=e.target.value)}/></label>
      {page!=='运行设置'&&settings}
      <button onClick={()=>go('触发')}>触发规则　{(item.rules?.length??0)+Number(!!item.hotkey)}</button>
    </>,sidebar)}
  </>
}

export function RunSettings({doc,item,change,compact=false}:{doc:Library;item:Item;change:(edit:(it:Item)=>void)=>void;compact?:boolean}){
  const effective=(key:keyof Settings)=>inherited(doc,item,key)
  const field=(key:keyof Settings,label:string,control:React.ReactNode)=><div key={key}>
    <div className="row"><span>{label}</span>{item[key]!==undefined?<button onClick={()=>change(it=>delete it[key])}>恢复继承</button>:<small>{effective(key).source}</small>}</div>
    {control}
  </div>
  const time=(key:'delay'|'times'|'interval'|'limit'|'jitter'|'spread'|'retryDelay'|'retries',label:string)=>field(key,label,
    <input aria-label={label} value={String(effective(key).value??(key==='times'?1:key==='retryDelay'?200:0))} onChange={e=>change(it=>it[key]=e.target.value)}/>)
  return <>
    {field('target','生效范围',<TargetPicker item={{...item,target:effective('target').value as Target|null}} change={t=>change(it=>it.target=t??null)}/>)}
    {time('delay','启动延迟（毫秒）')}
    {!compact&&<>
      {field('focus','目标失焦',<select aria-label="目标失焦" value={String(effective('focus').value??'continue')} onChange={e=>change(it=>it.focus=e.target.value)}>
        <option value="continue">继续</option><option value="pause">暂停至重新聚焦</option><option value="stop">停止</option></select>)}
      <h3>执行方式</h3>
      {time('times','执行次数')}{time('interval','重复间隔（毫秒）')}
      {field('restart','重复启动',<select aria-label="重复启动" value={effective('restart').value?'yes':'no'} onChange={e=>change(it=>it.restart=e.target.value==='yes')}><option value="no">忽略</option><option value="yes">停止后重新开始</option></select>)}
      <details><summary>高级设置</summary>
        {time('limit','最长运行时间（毫秒，0 不限）')}{time('jitter','时间随机浮动（± 毫秒）')}
        {time('spread','坐标随机浮动（± 像素）')}
        {(['onStart','onEnd','onStop'] as const).map((key,i)=>field(key,['开始前','正常结束后','终止后'][i],
          <select aria-label={key} value={String(effective(key).value??'')} onChange={e=>change(it=>it[key]=e.target.value)}>
            <option value="">无关联宏</option>
            {doc.items.filter(it=>it.kind==='macro'&&it.id!==item.id).map(it=><option key={it.id} value={it.id}>{it.name}</option>)}
          </select>))}
      </details>
      <details><summary>异常处理</summary>
        {time('retries','窗口找图、找色未命中重试次数')}
        {time('retryDelay','重试间隔（毫秒）')}
        <small>仅坐标输出在未命中时重新取帧。布尔输出直接返回真假。外部操作结果未知时停止，不自动重放。</small>
      </details>
    </>}
  </>
}

export function RunCenter({doc,select}:{doc:Library;select:(id:string)=>void}){
  const [runs,set]=useState<Record<string,Instance>>({})
  const [error,fail]=useState('')
  useEffect(()=>{
    let live=true
    const poll=()=>invoke<typeof runs>('runs').then(data=>{if(live)set(data)}).catch(e=>fail(String(e)))
    poll()
    const timer=setInterval(poll,350)
    return ()=>{live=false;clearInterval(timer)}
  },[])
  return <details className="center"><summary>运行中心　{Object.keys(runs).length}</summary>
    {error&&<em>{error}</em>}
    {Object.entries(runs).map(([id,r])=><div key={r.run}>
      <button onClick={()=>select(id)}>{doc.items.find(it=>it.id===id)?.name??id}</button>
      <small>{r.heldPause?'按住暂停':r.manual?'手动暂停':r.unfocused?'等待聚焦':r.paused?'断点暂停':'执行中'} · {r.current?.path}</small>
      <div className="actions"><button onClick={()=>invoke('pause_macro',{run:r.run,paused:!r.manual}).catch(e=>fail(String(e)))}>{r.manual?'恢复':'暂停'}</button>
        <button onClick={()=>invoke('stop_macro',{run:r.run}).catch(e=>fail(String(e)))}>停止实例</button></div>
    </div>)}
  </details>
}
