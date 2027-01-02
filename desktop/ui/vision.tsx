import {Picker} from './tools'
import {useEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {inherited,type Step,type Library,type Item} from './model'

export function VisionFields({step,item,doc,change}:{step:Step;item:Item;doc:Library;change:(s:Partial<Step>)=>void}){
  const target=step.target!==undefined?step.target:inherited(doc,item,'target').value as Item['target']
  const vars=[...item.variables??[],...(doc.globals??[]).map(v=>({...v,name:'全局.'+v.name}))]
  const types=step.kind==='extension'?[step.outputType??'']:step.kind==='capture'?['image']:step.kind==='ocr'?['text']:['point','boolean']
  const [url,show]=useState('')
  const [error,fail]=useState('')
  const [size,measure]=useState('')
  const [crop,rect]=useState<number[]>()
  const anchor=useRef<number[]>([])
  const file=useRef<HTMLInputElement>(null)
  const img=useRef<HTMLImageElement>(null)
  const template=step.kind==='findImage'
  const asset=template?step.value:step.source??''
  const token=useRef(0)
  useEffect(()=>{
    let live=true
    show('');fail('');rect(undefined)
    if(asset&&!asset.startsWith('$'))invoke<string>('preview_image',{id:asset}).then(src=>{if(live)show(src)}).catch(e=>{if(live)fail(String(e))})
    return ()=>{token.current++;live=false}
  },[asset])
  async function acquire(image?:Blob){
    const generation=++token.current
    try{
      let id:string
      if(image){
        const canvas=document.createElement('canvas')
        const bitmap=await createImageBitmap(image)
        if(bitmap.width*bitmap.height>16000000){bitmap.close();throw Error('图片超过 1600 万像素')}
        canvas.width=bitmap.width;canvas.height=bitmap.height
        canvas.getContext('2d')!.drawImage(bitmap,0,0)
        bitmap.close()
        id=await invoke('import_image',{data:canvas.toDataURL().split(',')[1]})
      }else{
        if(!target)throw Error('请先在运行设置中绑定窗口')
        id=await invoke('capture_image',{target})
      }
      if(token.current===generation){fail('');rect(undefined);change(template?{value:id}:{source:id})}
    }catch(e){fail(String(e))}
  }
  function coords(e:React.PointerEvent){
    const node=img.current!,box=node.getBoundingClientRect()
    return [Math.floor(Math.min(1,Math.max(0,(e.clientX-box.left)/box.width))*node.naturalWidth),
      Math.floor(Math.min(1,Math.max(0,(e.clientY-box.top)/box.height))*node.naturalHeight)]
  }
  function apply(){
    if(!crop)return
    const [x,y,w,h]=crop
    if(!template){change({region:crop.join(',')});rect(undefined);return}
    const canvas=document.createElement('canvas');canvas.width=w;canvas.height=h
    canvas.getContext('2d')!.drawImage(img.current!,x,y,w,h,0,0,w,h)
    canvas.toBlob(blob=>{if(blob)void acquire(blob)})
  }
  const images=vars.filter(v=>v.type==='image').map(v=><option key={v.name} value={'$'+v.name}>{'$'+v.name}</option>)
  return <>
    <label>画面来源<select value={step.source??''} onChange={e=>change({source:e.target.value})}>
      <option value="">绑定窗口 · 实时</option>{images}
      {step.source&&!step.source.startsWith('$')&&<option value={step.source}>固定图片</option>}
    </select></label>
    {template&&<label>模板图片<select value={step.value.startsWith('$')?step.value:''} onChange={e=>change({value:e.target.value})}>
      <option value="">固定图片</option>{images}</select></label>}
    <div className="picture" tabIndex={0} onDragOver={e=>e.preventDefault()} onDrop={e=>{e.preventDefault();if(e.dataTransfer.files[0])void acquire(e.dataTransfer.files[0])}}
      onPaste={e=>{if(e.clipboardData.files[0]){e.preventDefault();void acquire(e.clipboardData.files[0])}}}>
      {url&&<><div className="crop"><img src={url} ref={img} draggable={false} onLoad={e=>measure(e.currentTarget.naturalWidth+' × '+e.currentTarget.naturalHeight)}
        onPointerDown={e=>{e.currentTarget.setPointerCapture(e.pointerId);anchor.current=coords(e);rect(undefined)}}
        onPointerMove={e=>{if(!e.currentTarget.hasPointerCapture(e.pointerId))return
          const [a,b]=anchor.current,[x,y]=coords(e)
          rect([Math.min(a,x),Math.min(b,y),Math.abs(a-x),Math.abs(b-y)])}}/>
        {crop&&img.current&&<i style={{left:100*crop[0]/img.current.naturalWidth+'%',top:100*crop[1]/img.current.naturalHeight+'%',width:100*crop[2]/img.current.naturalWidth+'%',height:100*crop[3]/img.current.naturalHeight+'%'}}/>}</div>
        <small>{size} · 拖动框选</small></>}
      {crop&&crop[2]>0&&crop[3]>0&&<button onClick={apply}>{template?'裁剪模板':'使用区域'} {crop.join(',')}</button>}
      <div className="actions"><Picker label="屏幕截图" region image done={async p=>{
        const generation=++token.current
        try{
          const id=await invoke<string>('import_image',{data:p.crop()})
          if(generation===token.current)change(template?{value:id}:{source:id})
        }catch(e){fail(String(e))}
      }}/><button onClick={()=>acquire()}>窗口截图</button><button onClick={()=>file.current?.click()}>导入</button></div>
      <input hidden type="file" ref={file} accept="image/png,image/jpeg" onChange={e=>{if(e.target.files?.[0])void acquire(e.target.files[0]);e.target.value=''}}/>
      <small>拖入或聚焦后粘贴{template?'模板':'固定画面'}</small>
      {error&&<em>{error}</em>}
    </div>
    {!step.source&&<div className="actions"><Picker target={target} requiresTarget region label="框选区域" done={p=>change({region:p.region})}/>{step.kind==='findColor'&&<Picker label="取色" done={p=>change({value:p.color})}/>}</div>}
    <label>区域<input placeholder="全部 · x,y,宽,高" value={step.region??''} onChange={e=>change({region:e.target.value})}/></label>
    {step.kind==='findColor'&&<label>颜色<input value={step.value} onChange={e=>change({value:e.target.value})}/></label>}
    {template&&<label>相似度 {step.similarity??95}%<input type="range" min={1} max={100} value={step.similarity??95} onChange={e=>change({similarity:+e.target.value})}/></label>}
    {step.kind.startsWith('find')&&<label>色差<input type="number" min={0} max={255} value={step.tolerance??0} onChange={e=>change({tolerance:+e.target.value})}/></label>}
    <label>结果保存到<select value={step.variable??''} onChange={e=>change({variable:e.target.value})}>
      <option value="">请选择变量</option>
      {vars.filter(v=>types.includes(v.type??'number')).map(v=><option key={v.name}>{v.name}</option>)}
    </select></label>
  </>
}
