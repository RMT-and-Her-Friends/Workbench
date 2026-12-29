// Moli renders the viewport. This local window receives pixels, never HTML,
// script, cookies, a CDP address or access to the user's browser profile.
import {spawn} from 'node:child_process'
import {createInterface} from 'node:readline'
import {fileURLToPath} from 'node:url'
import {RuntimeError} from './runtime.mjs'

const keys = new Set(['Enter','Backspace','Delete','ArrowLeft','ArrowRight','ArrowUp','ArrowDown',
  'Escape','Home','End','Tab','PageDown','PageUp','Space','Shift+Tab'])
const pixel = (v, size) => Number.isInteger(v) && v>=0 && v<size
const clean = text => text.replace(/[\u0000-\u001f\u2028-\u202e\u2066-\u2069]/g,' ').slice(0,120)

export async function openView(state, onClose, onFailure) {
  if (process.platform !== 'win32') throw new RuntimeError('view_missing')
  const exe=fileURLToPath(new URL('./bin/rmt-browser-view.exe',import.meta.url))
  const child=spawn(exe,[],{cwd:state.dir,windowsHide:true,stdio:['pipe','pipe','ignore']})
  const lines=createInterface({input:child.stdout})
  let closed=false, timer, deadline, shown, last, status='', pending=0
  const ready=Promise.withResolvers()
  const exited=new Promise(resolve=>child.once('close',resolve))
  async function close(){
    if(!closed){
      closed=true
      clearTimeout(timer)
      clearTimeout(deadline)
      lines.close()
      child.stdin.end()
      const force=setTimeout(()=>child.kill(),700)
      await exited
      clearTimeout(force)
    }else await exited
  }
  function lost(){
    if(closed)return
    ready.reject(new RuntimeError('view_missing'))
    void close()
    onClose()
  }
  async function frame(){
    if(closed)return
    const current=state.current, page=state.tabs.get(current)
    try {
      if(page&&!page.isClosed()&&!child.stdin.writableNeedDrain){
        const tabs=await Promise.all([...state.tabs].map(async ([id,p])=>({id,title:clean(await p.title().catch(()=>''))})))
        const image=await page.screenshot({type:'png',timeout:2200,scale:'css'})
        if(closed||state.current!==current||state.tabs.get(current)!==page)return
        if(status==='正在刷新页面')status=''
        const title=tabs.find(t=>t.id===current)?.title||'网页'
        const key=JSON.stringify({current,title,tabs,status})
        if(last?.key===key&&last.image.equals(image))return
        if(image.length>4*1024*1024)return
        last={key,image}
        shown=page
        child.stdin.write(JSON.stringify({type:'frame',image:image.toString('base64'),title,status,tabs,current})+'\n')
      }else if(!page&&!child.stdin.writableNeedDrain){
        shown=null
        const tabs=await Promise.all([...state.tabs].map(async ([id,p])=>({id,title:clean(await p.title().catch(()=>''))})))
        if(closed||state.current!==current)return
        const key=JSON.stringify({type:'empty',tabs,status:tabs.length?'请选择标签页':'等待打开网页'})
        if(last?.key===key)return
        last={key}
        child.stdin.write(key+'\n')
      }
    }catch{
      // Navigation can discard a frame. Never act on a stale image.
      shown=last=null
      status='正在刷新页面'
    }finally{
      if(!closed)timer=setTimeout(frame,200)
    }
  }
  async function interact(msg,page){
    if(closed)return
    if(msg.type==='switch'){
      const target=state.tabs.get(msg.id)
      if(!target||target.isClosed())return
      await target.bringToFront()
      if(state.tabs.get(msg.id)===target) state.current=msg.id
      return
    }
    if(!page||page.isClosed()||page!==state.tabs.get(state.current))return
    if(msg.type==='click'&&pixel(msg.x,1280)&&pixel(msg.y,720))
      await page.mouse.click(msg.x,msg.y)
    else if(msg.type==='wheel'&&Number.isInteger(msg.delta))
      await page.mouse.wheel(0,Math.max(-1500,Math.min(msg.delta,1500)))
    else if(msg.type==='text'&&typeof msg.text==='string'&&msg.text.length<=1024)
      await page.keyboard.insertText(msg.text)
    else if(msg.type==='key'&&keys.has(msg.key))await page.keyboard.press(msg.key)
    status=''
  }
  child.once('error',lost)
  child.once('close',lost)
  child.stdin.on('error',lost)
  let input=Promise.resolve()
  lines.on('line',line=>{
    let msg
    try{msg=JSON.parse(line)}catch{return}
    if(msg?.type==='close')return lost()
    if(msg?.type==='ready')return ready.resolve()
    if(!msg||pending>=48||closed)return
    const page=shown
    pending++
    input=input.then(()=>interact(msg,page)).catch(()=>{
      if(!closed){status='本次操作未完成，请检查页面';onFailure()}
    })
      .finally(()=>pending--)
  })
  deadline=setTimeout(()=>ready.reject(new RuntimeError('view_missing')),5000)
  try { await ready.promise }catch(error){await close();throw error}
  clearTimeout(deadline)
  void frame()
  return {close}
}
