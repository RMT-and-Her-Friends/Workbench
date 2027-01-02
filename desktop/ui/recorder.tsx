import {useEffect,useMemo,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {arrange,intervals,mergeInterval,type Sample} from './recording'
import {catalog} from './catalog'
import type {Library,Step,Target} from './model'

export function Recorder({target,finish,defaults,after}:{target?:Target|null;finish:(steps?:Step[])=>void;defaults?:Library['recording'];after:number}){
  const [token]=useState(()=>crypto.randomUUID())
  const [state,set]=useState<'ready'|'live'|'external'|'paused'|'review'>('ready')
  const [external,choose]=useState(!!target&&defaults?.surface!==true)
  const [buttons,select]=useState<string[]>([])
  const [message,notify]=useState('')
  const [excluded,exclude]=useState(new Set<string>())
  const inTarget=state==='external'
  const [samples,record]=useState<Sample[]>([])
  const [spacing,threshold]=useState(mergeInterval(defaults?.spacing))
  const [pad,listenPad]=useState(false)
  const [padStatus,status]=useState('')
  const [track,follow]=useState(defaults?.track===true)
  const [error,fail]=useState('')
  const [picture,show]=useState('')
  const surface=useRef<HTMLDivElement>(null)
  const pressed=useRef(new Map<string,string>())
  const clock=useRef({start:0,elapsed:0})
  const live=state==='live'
  const result=useMemo(()=>state==='review'?arrange(samples,spacing,track):{steps:[],discarded:0},[state,samples,spacing,track])
  const included=result.steps.filter(s=>!excluded.has(s.id))
  async function startTarget(){
    set('external');fail('');notify('')
    try{
      const data=await invoke<{samples:Sample[];reason:string;elapsed:number}>('record_target',{token,target,buttons,gamepad:pad})
      const offset=clock.current.elapsed
      const batch=data.samples.map(s=>({...s,at:s.at+offset}))
      clock.current.elapsed+=data.elapsed
      if(batch.length)record(old=>[...old,...batch,{type:'pause',at:offset+data.elapsed}])
      notify(data.reason)
    }catch(e){fail(String(e))}
    finally{set(prev=>prev==='review'?'review':'paused')}
  }
  useEffect(()=>{
    let active=true
    const end=()=>invoke('record_session',{active:false,token})
    invoke('record_session',{active:true,token}).then(async()=>{
      if(!active){await end();return}
      if(target){
        try{
          const src=await invoke<string>('capture_image',{target,preview:true})
          if(active)show(src)
        }catch(e){if(active)fail(String(e))}
      }
      if(active)set(prev=>prev==='ready'?'paused':prev)
    }).catch(e=>fail(String(e)))
    const timer=setInterval(async()=>{
      const status=await invoke<{recording:string|null}>('trigger_status')
      if(active&&status.recording!==token){set(current=>current==='review'?current:'review');clearInterval(timer)}
    },250)
    return ()=>{active=false;clearInterval(timer);void end()}
  },[])
  useEffect(()=>{
    if(state==='review')void invoke('record_session',{active:false,token})
  },[state])
  function sample(event:Omit<Sample,'at'>){
    if(!live)return
    const at=clock.current.elapsed+Math.round(performance.now()-clock.current.start)
    record(old=>[...old,{...event,at}])
  }
  useEffect(()=>{
    if(!live||!pad)return
    let active=true,timer:number
    let previous:string[]|undefined
    async function poll(){
      try{
        const down=await invoke<string[]|null>('pad_buttons')
        if(!active)return
        if(!down){
          if(previous)sample({type:'pause'})
          previous=undefined
          status('未连接 XInput 手柄')
        }else{
          status('手柄 · '+(down.join(' + ')||'就绪'))
          if(previous){
            for(const key of previous)if(!down.includes(key))sample({type:'up',key})
            for(const key of down)if(!previous.includes(key))sample({type:'down',key})
          }
          previous=down
        }
      }catch(err){if(active)fail(String(err))}
      if(active)timer=window.setTimeout(poll,16)
    }
    void poll()
    return ()=>{active=false;clearTimeout(timer)}
  },[pad,live])
  function pause(){
    if(!live)return
    sample({type:'pause'})
    clock.current.elapsed+=Math.round(performance.now()-clock.current.start)
    pressed.current.clear()
    set('paused')
  }
  function point(e:React.MouseEvent){
    const box=e.currentTarget.getBoundingClientRect()
    const img=e.currentTarget.querySelector('img')
    const x=img?.naturalWidth??box.width,y=img?.naturalHeight??box.height
    return [Math.max(0,Math.min(Math.floor((e.clientX-box.left)*x/box.width),x-1)),Math.max(0,Math.min(Math.floor((e.clientY-box.top)*y/box.height),y-1))].join(',')
  }
  const mouse=['left','middle','right']
  const count=samples.filter(s=>s.type!=='pause').length
  const resume=state==='paused'&&count>0
  return <div className="scroll recorder">
    <div className="row"><h3>{inTarget?'目标窗口录制':live?'● 正在录制':state==='review'?'整理录制':resume?'已暂停':'录制'}{state==='review'?` · 已选 ${included.length} / ${result.steps.length} 步`:count>0?` · ${count} 个事件`:''}</h3>
      <div className="actions">
        {state==='paused'&&<button className="primary" onClick={()=>{
          if(external){void startTarget();return}
          clock.current.start=performance.now();set('live');surface.current?.focus()
        }}>{resume?'继续录制':external?'在目标窗口录制':'开始录制'}</button>}
        {live&&<button onMouseDown={e=>e.preventDefault()} onClick={pause}>暂停录制</button>}
        {!inTarget&&state!=='review'&&count>0&&<button onClick={()=>{pause();set('review')}}>整理</button>}
        <button onClick={()=>finish()}>丢弃</button>
      </div>
    </div>
    <small>{after?`插入到第 ${after} 步之后`:'插入到宏末尾'}</small>
    {error&&<em>{error}</em>}
    {message&&<small role="status">{message}</small>}
    {state!=='review'?<>
      <div className="actions">
        {target&&['目标窗口','采集区'].map((label,i)=><button key={label} disabled={live||inTarget||!!samples.length} aria-pressed={external===(i===0)} onClick={()=>choose(i===0)}>{label}</button>)}
        <button disabled={live||inTarget} aria-pressed={pad} onClick={()=>listenPad(!pad)}>{pad?'已开启手柄录制':'同时录制手柄'}</button>{live&&pad&&<small>{padStatus}</small>}</div>
      {external?<div className="settings">
        <strong>{target?.title}</strong>
        <small>仅录制前台目标客户区的鼠标和选定操作键，支持 Ctrl、Alt 或 Shift 组合。切换窗口、进入标准编辑框或按 Esc 暂停。操作会实际作用于目标。</small>
        {inTarget&&<small>若未自动切换，请在 10 秒内激活目标窗口。看到「录制中」后再操作。</small>}
        <div className="actions">
          <input disabled={inTarget} readOnly aria-label="添加操作键" placeholder="按键添加，最多 4 个" onKeyDown={e=>{
            if(e.key==='Tab')return
            e.stopPropagation();e.preventDefault()
            const key=e.code.replace(/^(Key|Digit)/,'')
            if(!e.repeat&&buttons.length<4&&!buttons.includes(key)&&/^(?:[A-Z0-9]|F(?:[1-9]|1\d|2[0-4])|Enter|Space)$/.test(key))select([...buttons,key])
          }}/>
          {buttons.map(key=><button disabled={inTarget} key={key} title="移除操作键" onClick={()=>select(buttons.filter(k=>k!==key))}>{key} ×</button>)}
        </div>
        <small>不采集文本内容。部分模拟输入无法区分，请避免同时回放。单段最多 10 分钟或约 3 万个事件。</small>
      </div>:<>
      <small>键鼠只采集下方区域内的操作，失焦暂停。{picture?'截图为静态背景，按原始像素换算。':'未绑定窗口时使用区域内坐标。'} Esc 暂停。</small>
      <div tabIndex={0} ref={surface} className="surface" onBlur={pause} onContextMenu={e=>e.preventDefault()}
        onPointerDown={e=>{e.currentTarget.focus();e.currentTarget.setPointerCapture(e.pointerId);if(mouse[e.button])sample({type:'down',key:mouse[e.button],point:point(e)})}}
        onPointerMove={e=>sample({type:'move',point:point(e)})}
        onPointerUp={e=>{if(mouse[e.button])sample({type:'up',key:mouse[e.button],point:point(e)})}}
        onWheel={e=>sample({type:'wheel',point:point(e),delta:e.deltaY>0?-1:1})}
        onKeyDown={e=>{
          if(!live)return
          e.stopPropagation();e.preventDefault()
          if(e.key==='Escape'){pause();return}
          const key=e.code.replace(/^(Key|Digit)/,'')
          if(e.repeat||!/^(?:[A-Z0-9]|F(?:[1-9]|1\d|2[0-4])|Enter|Space|Tab)$/.test(key))return
          const combo=[e.ctrlKey&&'Ctrl',e.altKey&&'Alt',e.shiftKey&&'Shift',key].filter(Boolean).join('+')
          pressed.current.set(e.code,combo);sample({type:'down',key:combo})
        }} onKeyUp={e=>{const key=pressed.current.get(e.code);if(key)sample({type:'up',key});pressed.current.delete(e.code)}}>
        {picture?<img draggable={false} src={picture}/>:<span>录制区域</span>}
      </div></>}
    </>:<>
      <div className="actions"><button aria-pressed={track} onClick={()=>follow(!track)}>保留轨迹</button>
        <select value={spacing} onChange={e=>threshold(+e.target.value)}>{intervals.map(n=><option key={n} value={n}>合并 {n} ms 内的间隔</option>)}</select>
        <button className="primary" disabled={!included.length} onClick={()=>finish(included)}>插入 {included.length} 步</button></div>
      <small>按住最长保留 5 秒，拖动简化为直线。{result.discarded>0&&`已跳过 ${result.discarded} 个未配对事件。`}</small>
      {!result.steps.length&&<p>没有可插入的步骤。若只录了鼠标移动，请开启「保留轨迹」。</p>}
      {result.steps.map((s,i)=><label className="record-step" key={s.id}>
        <input type="checkbox" checked={!excluded.has(s.id)} onChange={()=>{const next=new Set(excluded);if(!next.delete(s.id))next.add(s.id);exclude(next)}}/>
        <small>{String(i+1).padStart(2,'0')}</small>
        {catalog[s.kind].label}
        <span>{s.value}{s.kind==='wait'?' ms':''}{s.kind==='drag'&&' → '+s.end}</span>
        {s.duration&&<small>{s.duration} ms</small>}
      </label>)}
    </>}
  </div>
}
