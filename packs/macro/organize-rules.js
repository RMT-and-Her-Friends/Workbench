import {currentDefinition,savedDefinition,toolIdentity as identity} from './tool-definition.js'

import {resultShadows} from './variable-links.js'

export function selected(rows){
  const result=[],restored=[]
  let elapsed=0
  for(const [i,row] of rows.entries()){
    elapsed+=restored[i]??0
    if(!row.check.checked&&row.gapsWithoutGestureMs){
      // Replace the press gap with the original intervening gaps. The last
      // entry carries the time to release into the next action, if any.
      for(const [j,ms] of row.gapsWithoutGestureMs.entries())restored[i+1+j]=ms
      continue
    }
    elapsed+=row.gapMs
    if(!row.check.checked)continue
    const {step,source}=row.variants[row.choice.value]
    result.push({index:i+1,step,source,variants:row.variants.filter(Boolean),gapMs:result.length?elapsed:0})
    elapsed=0
  }
  return result
}

// The recorder owns all action arguments. Suggestions select local rewrites by
// ID only, so an organizer never gets to supply a tool, argument or branch.
export const gap=(row,timing)=>timing==='keep'?row.gapMs:timing==='ignore'?0:timing
const target=step=>JSON.stringify(step.args.window_id?.$window)
const literal=step=>step.server==='uia'&&step.rawName==='set_control_value'?'value':
  step.server==='input'&&step.rawName==='type_text'?'text':null
const detector=s=>s?.readOnly===true&&s.macro?.trigger?.mode==='poll'&&s.macro.condition&&!s.flow&&s.confirm!=='question'

function catalog(tools){
  const all=new Map(tools.filter(s=>!s.blocked).map(s=>[identity(s),s]))
  const builtin=(server,rawName)=>all.get(identity({plugin:'rmt-'+server,server,rawName}))
  function current(step){
    const s=all.get(identity(step))
    if(s&&!s.flow&&step.kind==='tool'&&currentDefinition(step,s))return s
  }
  return {current,wait:builtin('basic','wait'),repeat:builtin('basic','repeat_count'),
    until:builtin('basic','wait_condition'),find:builtin('uia','find_control')}
}

// Keep the distinction between desktop coordinates and window-relative ones.
function action({step,source},current){
  const s=current(step)
  if(!s||s.group==='external'||step.failure||step.saveAs)return
  if(s.plugin==='rmt-input'&&s.server==='input'){
    if(source==='input')return s.rawName
    if(source==='screen'&&s.rawName==='screen_mouse'){
      return step.args.action==='move'?'move_mouse':step.args.action==='scroll'?'scroll_mouse':'screen_mouse'
    }
  }
  if(!target(step))return
  if(source==='window'&&s.plugin==='rmt-desktop'&&s.server==='desktop'&&s.rawName==='focus_window')return s.rawName
  if(['control','text'].includes(source)&&s.plugin==='rmt-uia'&&s.server==='uia')return s.rawName
}

export function candidates(rows,tools,names=[],timing='keep',macroSteps=[]){
  const {current,repeat,until,find}=catalog(tools)
  const result=[],used=new Set(names)
  const actions=rows.map(row=>action(row,current))
  const ms=i=>gap(rows[i],timing)
  const args=i=>rows[i].step.args
  const consecutive=i=>i>0&&rows[i].index===rows[i-1].index+1&&actions[i]&&actions[i-1]
  const adjacent=i=>consecutive(i)&&(rows[i].source==='screen'&&rows[i-1].source==='screen'||
    target(rows[i].step)&&target(rows[i].step)===target(rows[i-1].step))
  function offer(kind,i,j,title,reason,after,details){
    const start=rows[i].index,end=rows[j].index
    result.push({id:[kind,start,end].join('-'),kind,start,end,title,reason,after,...details})
  }
  for(const [i,{step,variants}] of rows.entries()){
    const s=current(step)
    if(!s)continue
    if(detector(s)&&!step.failure){
      offer('retry',i,i,'检测失败时重试','此动作声明为可轮询的只读检测。','执行出错时每隔 500 ms 重试，最多 2 次。正常未命中不重试。')
    }
    const screenClick=actions[i]==='screen_mouse'&&step.args.action==='click'
    if((actions[i]==='click_window'||screenClick)&&step.args.button==='left'){
      const choice=variants.findIndex(v=>action(v,current)==='invoke_control'&&
        (!target(step)||target(step)===target(v.step)))
      if(choice>=0){
        const selector=variants[choice].step.args
        const label=selector.name||selector.automation_id||'录制的控件'
        offer('control',i,i,'改用控件调用','录制时已识别出可直接调用的控件。',
          '调用「'+label.slice(0,48)+'」，不移动鼠标。',{choice})
      }
    }
    if(i&&timing==='keep'&&ms(i)>=1500&&['invoke_control','set_control_value'].includes(actions[i])&&
      until?.flow?.probe&&detector(find)&&find.macro.condition.field==='found'&&find.macro.condition.equals===true){
      offer('wait',i,i,'等待控件出现','操作前空等了 '+ms(i)+' ms。','每 500 ms 查找控件，找到或等满 '+ms(i)+' ms 后执行原操作。')
    }
  }

  // Every field other than those explicitly aggregated must agree, including
  // input backend, axis, modifiers, coordinates and parent control selectors.
  const omit={move_mouse:['x','y'],press_key:['hold_ms'],scroll_mouse:['steps'],
    type_text:['text'],set_control_value:['value']}
  const signatures=actions.map((name,i)=>{
    if(!Object.hasOwn(omit,name))return
    const a={...args(i)}
    for(const k of omit[name])delete a[k]
    return JSON.stringify(a)
  })
  for(let i=0;i<rows.length;i++){
    const name=actions[i],first=args(i)
    if(!signatures[i]||first.relative||first.duration_ms||first.count>1||first.interval_ms)continue
    let end=i,steps=first.steps,held=first.hold_ms??0,delay=0,length=Array.from(first.text||'').length
    for(let k=i+1;k<rows.length&&adjacent(k)&&actions[k]===name&&signatures[k]===signatures[i];k++){
      const a=args(k),pause=ms(k)
      if(name==='press_key'){
        const hold=a.hold_ms??0
        // rmt-input limits a single call to 32 presses and 10 s total.
        if(k-i>=32||pause>1000||Math.abs(hold-(first.hold_ms??0))>100)break
        const cost=Math.round((held+hold)/(k-i+1))*(k-i+1)+Math.round((delay+pause)/(k-i))*(k-i)
        if(cost>10000)break
        held+=hold
      }else{
        if(pause>500)break
        if(name==='scroll_mouse'){
          if(Math.sign(a.steps)!==Math.sign(steps)||Math.abs(steps+a.steps)>100)break
          steps+=a.steps
        }
        if(name==='type_text'){
          length+=Array.from(a.text).length
          if(length>512)break
        }
      }
      end=k
      delay+=pause
    }
    if(end===i)continue
    const count=end-i+1
    if(name==='move_mouse'){
      const {x,y}=args(end)
      offer('move',i,end,'精简鼠标移动','连续移动了 '+count+' 次。','跳过中间轨迹和停顿，直接移到 ('+x+', '+y+')。')
    }else if(name==='press_key'){
      const hold=Math.round(held/count),interval=Math.round(delay/(count-1))
      offer('key',i,end,'合并连续按键','相同按键连续触发。',first.key+' × '+count+'，每次按住 '+hold+' ms，间隔 '+interval+' ms。',{hold,interval})
    }else if(name==='scroll_mouse'){
      const direction=first.axis==='horizontal'?(steps>0?'右':'左'):(steps>0?'上':'下')
      offer('wheel',i,end,'合并连续滚动','鼠标位置、方向和滚动轴一致。','向'+direction+'滚动 '+Math.abs(steps)+' 格，去掉中间停顿。',{steps})
    }else if(name==='set_control_value'){
      offer('text',i,end,'保留最后一次填写','连续替换同一输入框的完整内容。','只填写最后的内容，跳过中间修改和停顿。')
    }else{
      offer('text',i,end,'合并连续文本','同一窗口连续输入了 '+count+' 段文字。','一次输入 '+length+' 个字符，去掉中间停顿。')
    }
    i=end
  }

  let serial=0,localHidden
  const texts=new Map()
  function variables(){
    for(const indices of texts.values()){
      if(indices.length<2)continue
      // Resolve the append point only for repeated text. Even a conditional
      // result can hide the local scope on one of the paths reaching it.
      localHidden??=resultShadows({steps:macroSteps}).get(macroSteps)?.has('局部')??false
      if(localHidden)break
      let name
      do{name='录制文本'+(++serial)}while(used.has(name)||used.has('局部.'+name))
      offer('variable',indices[0],indices.at(-1),'提取重复文本','同一窗口有 '+indices.length+' 处输入相同的文字。',
        '设置局部变量「'+name+'」，这些输入统一引用它。',{name,indices})
    }
    texts.clear()
  }
  for(const [i,{step}] of rows.entries()){
    if(!adjacent(i))variables()
    if(!step.disabled&&step.saveAs==='局部')break
    const key=actions[i]&&literal(step)
    const value=key&&step.args[key]
    if(typeof value!=='string'||!value.trim())continue
    if(!texts.has(value))texts.set(value,[])
    texts.get(value).push(i)
  }
  variables()

  if(repeat?.flow?.branches?.body){
    // Bound the search by phrase length. Comparing signatures avoids a new
    // serialized copy of each possible phrase in long recordings.
    const tokens=rows.map(({step},i)=>{
      if(!actions[i])return
      const a={...step.args}
      // Sampling jitter makes two taps almost never identical. Keep long
      // presses distinct, and tell the user which round supplies the timing.
      if(target(step)&&['press_key','key_chord'].includes(actions[i])&&a.hold_ms<=100)delete a.hold_ms
      return JSON.stringify([step.server,step.rawName,a])
    })
    let serial=1
    while(used.has('录制轮次'+serial)||used.has('局部.录制轮次'+serial))serial++
    const itemAs='录制轮次'+serial
    for(let i=0;i<rows.length;i++){
      if(!tokens[i])continue
      for(let size=2;size<=12&&i+size*2<=rows.length;size++){
        if(tokens[i]!==tokens[i+size]||tokens.slice(i,i+size).every(t=>t===tokens[i]))continue
        let k=i+1
        // A loop preserves the full target sequence, including explicit focus
        // changes. Unlike compaction it never combines keys across windows.
        while(k<rows.length&&consecutive(k)&&(k<i+size||tokens[k]===tokens[k-size]))k++
        const count=Math.floor((k-i)/size)
        if(count<2)continue
        const end=i+size*count-1
        offer('loop',i,end,'将重复片段转为循环','同一组动作连续出现 '+count+' 次。',
          '每轮 '+size+' 个动作，循环 '+count+' 次。按住时长和间隔采用首轮设置。',{size,count,itemAs})
        i=end
        break
      }
    }
  }
  return result.sort((a,b)=>a.start-b.start||a.end-b.end)
}

// Resolve the service's ordered recording plan strictly against the choices
// the user saw. Only the recorder has the original values and definitions.
export function recordingChoices(rows,accepted,{recording}){
  const invalid=()=>{throw Error('采纳的建议与所选内容不符。')}
  const pending=new Map(accepted.map(c=>[c.id,c])),result=[]
  if(!Array.isArray(recording)||pending.size!==accepted.length)invalid()
  let at=0
  for(const part of recording){
    if(!part||typeof part!=='object'||at>=rows.length)invalid()
    if(Object.hasOwn(part,'index')){
      if(Object.keys(part).length!==1||part.index!==rows[at++].index)invalid()
      continue
    }
    const choice=pending.get(part.id)
    if(!choice||Object.keys(part).length!==3||part.start!==choice.start||part.end!==choice.end||
      rows[at].index!==part.start||rows[at+part.end-part.start]?.index!==part.end)invalid()
    at+=part.end-part.start+1
    pending.delete(part.id)
    result.push(choice)
  }
  if(at!==rows.length||pending.size)invalid()
  return result
}

// Expand only the requested range when opening a comparison. Keeping the
// original row offsets preserves the incoming delay and variable references.
export function proposalSteps(rows,proposal,tools,timing){
  const first=rows.findIndex(row=>row.index===proposal.start)
  const last=first+proposal.end-proposal.start
  if(first<0||rows[last]?.index!==proposal.end)throw Error('录制范围已变化，请重新核对。')
  return compose(rows,new Map([[proposal.start,proposal]]),tools,()=>undefined,timing,first,last)
}

export function materialize(rows,accepted,tools,uuid,timing='keep',macroSteps){
  // Resolve IDs against the current local catalogue again. Never execute
  // instructions or accept replacement arguments from an organizer response.
  const selected=new Map()
  if(accepted.length){
    const available=new Map(candidates(rows,tools,[],timing,macroSteps).map(c=>[c.id,c]))
    for(const choice of accepted){
      const c=available.get(choice.id)
      if(!c||selected.has(c.start))throw Error('整理建议已变化，请重新选择。')
      if(c.kind==='variable'&&/^录制文本[1-9]\d*$/.test(choice.name))c.name=choice.name
      if(c.kind==='loop'&&/^录制轮次[1-9]\d*$/.test(choice.itemAs))c.itemAs=choice.itemAs
      selected.set(c.start,c)
    }
  }
  return compose(rows,selected,tools,uuid,timing,0,rows.length-1)
}

function compose(rows,selected,tools,uuid,timing,first,last){
  const {wait,repeat,until,find}=catalog(tools)
  const output=[]
  const tool=(s,args)=>({id:uuid(),kind:'tool',plugin:s.plugin,server:s.server,rawName:s.rawName,
    title:s.title||s.rawName,definition:savedDefinition(s),args:structuredClone(args)})
  const copy=step=>({...structuredClone(step),id:uuid()})
  const delay=i=>i?gap(rows[i],timing):0
  function waits(list,ms){
    const max=wait?.parameters?.properties?.milliseconds?.maximum||10000
    if(ms>0&&(!wait||max<1))throw Error('等待工具不可用，请选择忽略间隔。')
    while(ms>0){
      const milliseconds=Math.min(ms,max)
      list.push(tool(wait,{milliseconds}))
      ms-=milliseconds
    }
  }
  for(let i=first;i<=last;i++){
    const {index,step,variants}=rows[i],c=selected.get(index)
    if(c?.kind!=='wait')waits(output,delay(i))
    if(!c){output.push(copy(step));continue}
    selected.delete(index)
    const end=i+c.end-index
    if(c.kind==='loop'){
      const body=[]
      for(let k=i;k<i+c.size;k++){
        if(k!==i)waits(body,delay(k))
        body.push(copy(rows[k].step))
      }
      const loop={...tool(repeat,{count:c.count}),kind:'flow',branches:{body}}
      // Waiting unconditionally at the end would add an extra delay after
      // the final iteration. The bundled loop exposes a one-based index.
      if(delay(i+c.size)){
        const then=[]
        waits(then,delay(i+c.size))
        loop.itemAs=c.itemAs
        body.push({id:uuid(),kind:'if',left:loop.itemAs,op:'lt',right:c.count,then,else:[]})
      }
      output.push(loop)
    }else if(c.kind==='variable'){
      const hits=new Set(c.indices)
      output.push({id:uuid(),kind:'variable',scope:'local',op:'set',name:c.name,value:step.args[literal(step)]})
      for(let k=i;k<=end;k++){
        if(k!==i)waits(output,delay(k))
        const n=copy(rows[k].step)
        if(hits.has(k))n.args[literal(n)]={$var:'局部.'+c.name}
        output.push(n)
      }
    }else if(c.kind==='wait'){
      const {value,...selector}=step.args
      output.push({...tool(until,{when:'matched',interval_ms:500,timeout_ms:delay(i)}),kind:'flow',
        probe:tool(find,selector),branches:{matched:[],timeout:[]}},copy(step))
    }else if(c.kind==='control'){
      output.push(copy(variants[c.choice].step))
    }else{
      const n=copy(rows[end].step)
      if(c.kind==='key')Object.assign(n.args,{count:end-i+1,hold_ms:c.hold,interval_ms:c.interval})
      if(c.kind==='wheel')n.args.steps=c.steps
      if(c.kind==='retry')n.failure={retries:2,delayMs:500}
      if(c.kind==='text'&&n.rawName==='type_text')n.args.text=rows.slice(i,end+1).map(r=>r.step.args.text).join('')
      output.push(n)
    }
    i=end
  }
  if(selected.size)throw Error('整理建议有重叠，请重新选择。')
  return output
}
