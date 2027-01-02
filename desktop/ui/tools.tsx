import {useEffect,useRef,useState} from 'react'
import {createPortal} from 'react-dom'
import {invoke} from '@tauri-apps/api/core'
import {inherited,type Item,type Target,type Step,type Library} from './model'
import {useInstructions} from './instructions'
import {TargetPicker} from './run'
import {PanelsTopLeft} from 'lucide-react'

export const toolsPage:Item={kind:'folder',id:'@tools',name:'工具',steps:[],parent:null}
type Point={x:number;y:number}
type Frame={url:string;left:number;top:number;bounds:Point&{width:number;height:number}}
function position(img:HTMLImageElement,event:React.PointerEvent):Point{
  const b=img.getBoundingClientRect()
  const axis=(n:number,total:number,pixels:number)=>Math.max(0,Math.min(pixels-1,Math.floor(n/total*pixels)))
  return {x:axis(event.clientX-b.left,b.width,img.naturalWidth),y:axis(event.clientY-b.top,b.height,img.naturalHeight)}
}
type Pick={point:string;screen:string;color:string;region:string;window?:string;cursor?:string;crop:()=>string}
export function Picker({target,done,label='拾取',region=false,image=false,requiresTarget=false}:{target?:Target|null;done:(p:Pick)=>void;label?:string;region?:boolean;image?:boolean;requiresTarget?:boolean}){
  const [frame,set]=useState<Frame>()
  const [point,move]=useState<Point>({x:0,y:0})
  const [start,begin]=useState<Point>()
  const [error,fail]=useState('')
  const [color,tint]=useState('')
  const img=useRef<HTMLImageElement>(null)
  const zoom=useRef<HTMLCanvasElement>(null)
  async function desktop(){
    fail('')
    try{
      const result=await invoke<(Omit<Pick,'crop'>&{image:string|null})|null>('desktop_pick',{target:target??null,mode:image?'image':region?'region':'point'})
      if(result)done({...result,crop:()=>result.image??''})
    }catch(e){fail(String(e))}
  }
  function sample(p:Point){
    const image=img.current,ctx=zoom.current?.getContext('2d',{willReadFrequently:true})
    if(!image?.naturalWidth||!ctx)return
    move(p)
    ctx.imageSmoothingEnabled=false
    ctx.clearRect(0,0,110,110)
    ctx.drawImage(image,p.x-5,p.y-5,11,11,0,0,110,110)
    tint('#'+Array.from(ctx.getImageData(55,55,1,1).data.slice(0,3)).map(v=>v.toString(16).padStart(2,'0')).join('').toUpperCase())
    ctx.strokeStyle='#00aaff';ctx.strokeRect(49,49,12,12)
  }
  function confirm(p:Point){
    const image=img.current
    if(!frame||!image?.naturalWidth)return
    const from=start??p
    const x=Math.min(from.x,p.x),y=Math.min(from.y,p.y),w=Math.abs(p.x-from.x)+1,h=Math.abs(p.y-from.y)+1
    const crop=()=>{
      const canvas=document.createElement('canvas');canvas.width=w;canvas.height=h
      canvas.getContext('2d')!.drawImage(image,x,y,w,h,0,0,w,h)
      return canvas.toDataURL().split(',')[1]
    }
    const ctx=document.createElement('canvas').getContext('2d')!
    ctx.drawImage(image,p.x,p.y,1,1,0,0,1,1)
    const rgb='#'+Array.from(ctx.getImageData(0,0,1,1).data.slice(0,3)).map(n=>n.toString(16).padStart(2,'0')).join('').toUpperCase()
    done({point:[p.x,p.y].join(','),screen:[frame.left+p.x,frame.top+p.y].join(','),window:[frame.left+p.x-frame.bounds.x,frame.top+p.y-frame.bounds.y].join(','),crop,color:rgb,region:[x,y,w,h].join(',')})
    set(undefined)
  }
  return <>
    <button disabled={requiresTarget&&!target} title={requiresTarget&&!target?'请先绑定窗口':'隐藏工作台，在桌面上拾取'} onClick={desktop}>{label}</button>
    {target&&<button title={label+' · 从绑定窗口快照拾取'} onClick={async()=>{
      fail('');begin(undefined)
      try{set(await invoke<Frame>('pick_frame',{target}))}catch(e){fail(String(e))}
    }}><PanelsTopLeft/></button>}
    {error&&<em>{error}</em>}
    {frame&&createPortal(<div className="picker" role="dialog" aria-label="拾取目标画面" tabIndex={0} onKeyDown={e=>{
      e.stopPropagation()
      if(e.key==='Escape')set(undefined)
      if(e.target instanceof HTMLButtonElement)return
      if(e.key==='Enter')confirm(point)
      const image=img.current
      if(image&&e.key.startsWith('Arrow')){
        e.preventDefault()
        const dx=Number(e.key==='ArrowRight')-Number(e.key==='ArrowLeft'),dy=Number(e.key==='ArrowDown')-Number(e.key==='ArrowUp')
        sample({x:Math.max(0,Math.min(image.naturalWidth-1,point.x+dx)),y:Math.max(0,Math.min(image.naturalHeight-1,point.y+dy))})
      }
    }}>
      <div className="row"><h3>{target?.title} · {frame.bounds.width} × {frame.bounds.height}</h3>
        <span>{region?'拖动框选':'单击确认'} · 方向键微调 · Enter 确认</span>
        <button onClick={()=>set(undefined)}>取消 Esc</button></div>
      <div className="pickbody"><div className="crop">
        <img draggable={false} ref={img} src={frame.url} onLoad={e=>{e.currentTarget.closest<HTMLElement>('.picker')?.focus();sample({x:0,y:0})}}
          onPointerDown={e=>{e.currentTarget.setPointerCapture(e.pointerId);const p=position(e.currentTarget,e);sample(p);if(region)begin(p)}}
          onPointerMove={e=>sample(position(e.currentTarget,e))}
          onPointerUp={e=>confirm(position(e.currentTarget,e))}/>
        {img.current&&start&&<i style={{left:100*Math.min(start.x,point.x)/img.current.naturalWidth+'%',top:100*Math.min(start.y,point.y)/img.current.naturalHeight+'%',width:100*Math.abs(start.x-point.x)/img.current.naturalWidth+'%',height:100*Math.abs(start.y-point.y)/img.current.naturalHeight+'%'}}/>}
      </div><div><canvas width={110} height={110} ref={zoom}/><p>{point.x}, {point.y}</p><p style={{borderLeft:'15px solid '+color,paddingLeft:6}}>{color}</p></div></div>
    </div>,document.body)}
  </>
}

export function CoordinateFields({item,doc,step,patch}:{item:Item;doc:Library;step:Step;patch:(p:Partial<Step>)=>void}){
  const target=step.target!==undefined?step.target:inherited(doc,item,'target').value as Target|undefined
  function apply(p:Pick,key:'value'|'end'){
    const space=step.space??'client'
    const value=space==='screen'?p.screen:space==='window'?p.window:space==='cursor'?p.cursor:p.point
    if(value)patch({[key]:value})
  }
  const options={target:step.space==='cursor'?undefined:target,requiresTarget:!['cursor','screen'].includes(step.space??'client')}
  return <>
    <label>坐标系<select value={step.space??'client'} onChange={e=>patch({space:e.target.value})}>
      <option value="client">客户区</option><option value="window">窗口</option><option value="screen">屏幕</option><option value="cursor">相对指针</option>
    </select></label>
    <label>偏移<input placeholder="0,0" value={step.offset??''} onChange={e=>patch({offset:e.target.value})}/></label>
    <Picker {...options} done={p=>apply(p,'value')}/>
    {step.kind==='drag'&&<Picker {...options} label="拾取终点" done={p=>apply(p,'end')}/>}
  </>
}

export function Tools(){
  const plugins=useInstructions()
  const [instruction,chooseInstruction]=useState('')
  const [target,bind]=useState<Target>()
  const [sample,set]=useState<Pick>()
  const [asset,store]=useState('')
  const [text,report]=useState('')
  const [button,key]=useState('F6')
  const [pressed,state]=useState<boolean|null>(null)
  const [info,diagnose]=useState<{directory:string;check:string;interrupted:number;version:string;webview:{version?:string;explicit:boolean};portable:boolean;monitors:number[];pads:number[]}>()
  const [detect,test]=useState(false)
  useEffect(()=>{
    if(!detect)return
    const timer=setInterval(()=>invoke<boolean|null>('button_state',{name:button}).then(state),80)
    return ()=>clearInterval(timer)
  },[button,detect])
  async function read(data:string,ocr:boolean){
    try{
      const id=await invoke<string>('import_image',{data})
      store(await invoke<string>('preview_image',{id}))
      if(!ocr)report('已保存截图 '+id)
      else if(instruction)report(String(await invoke('run_image_instruction',{instruction,asset:id})))
      else report(await invoke<string>('tool_ocr',{asset:id}))
    }catch(e){report(String(e))}
  }
  return <div className="scroll settings"><h3>窗口与识别</h3>
    {plugins.errors.map(e=><em key={e}>{e}</em>)}
    {(plugins.entries.length>0||instruction)&&<label>图片处理指令<select value={instruction} onChange={e=>chooseInstruction(e.target.value)}>
      <option value="">识别文字 · Windows OCR</option>
      {plugins.entries.map(p=><option key={p.id} value={p.id}>{p.label}</option>)}
      {instruction&&!plugins.entries.some(p=>p.id===instruction)&&<option value={instruction}>插件不可用</option>}
    </select></label>}
    <TargetPicker item={{...toolsPage,target}} change={next=>{bind(next);set(undefined)}}/>
    <div className="actions"><Picker target={target} label="坐标与颜色" done={set}/>
      <Picker target={target} label="框选截图" image region done={p=>{set(p);void read(p.crop(),false)}}/>
      <Picker target={target} label={instruction?"处理截图":"截图取字"} image region done={p=>{set(p);void read(p.crop(),true)}}/></div>
    {sample&&<code>{target&&<>客户区 {sample.point} · </>}屏幕 {sample.screen} · {sample.color}</code>}
    <label>{instruction?"处理图片":"图片取字"}<input type="file" accept="image/png,image/jpeg" onChange={async e=>{
      const f=e.target.files?.[0];if(!f)return
      try{
        const bmp=await createImageBitmap(f)
        const canvas=document.createElement('canvas');canvas.width=bmp.width;canvas.height=bmp.height
        canvas.getContext('2d')!.drawImage(bmp,0,0);bmp.close()
        await read(canvas.toDataURL().split(',')[1],true)
      }catch(err){report(String(err))}
    }}/></label>
    {asset&&<img style={{maxHeight:200,objectFit:'contain'}} src={asset}/>}
    <p style={{overflowWrap:'anywhere'}}>{text}</p>
    <h3>本机诊断</h3>
    <button onClick={()=>invoke<NonNullable<typeof info>>('diagnostics').then(diagnose).catch(e=>report(String(e)))}>检查数据与设备</button>
    {info&&<div style={{overflowWrap:'anywhere',userSelect:'text'}}>
      <p>开发版 {info.version} · {info.portable?'便携':'默认'}目录 · {info.directory}</p>
      <p>WebView2 {info.webview.version??'版本未知'} · {info.webview.explicit?'指定运行时目录':'系统自动发现'}</p>
      <p>{'SQLite 检查 '+info.check+' · 历史中断 '+info.interrupted+' 次'}</p>
      <p>{'屏幕缩放 '+info.monitors.map(m=>Math.round(m*100)+'%').join(' / ')+' · '+(info.pads.length?'XInput 槽位 '+info.pads.join('、'):'未发现 XInput 手柄')}</p>
    </div>}
    <h3>设备检测</h3>
    <div className="actions"><input value={button} onChange={e=>key(e.target.value)} placeholder="F6 / Mouse.Left / Pad.A"/>
      <button onClick={()=>test(!detect)}>{detect?'结束检测':'开始检测'}</button>
      {detect&&<small>{pressed===null?'未知按键':pressed?'按下':'松开'}</small>}</div>
  </div>
}
export function StepWindow({item,step,patch}:{item:Item;step:Step;patch:(window:Target|null|undefined)=>void}){
  if(!['pad','click','move','scroll','drag','text','press','chord','windowInfo','windowExists','focusWindow','moveWindow','resizeWindow','waitWindow','waitScreen','capture','findColor','findImage','ocr','extension'].includes(step.kind)||step.source)return null
  return <details key={step.id} open={step.target!==undefined}>
    <summary>{step.target===undefined?'目标窗口 · 继承宏设置':step.target?.title||'需要重新绑定指令窗口'}</summary>
    <TargetPicker item={{...item,target:step.target}} change={t=>patch(t??null)}/>
    {step.target!==undefined&&<button onClick={()=>patch(undefined)}>恢复继承</button>}
  </details>
}
