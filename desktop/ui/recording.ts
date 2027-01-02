import type {Step} from './model'
export const intervals=[10,50,100,250]
export function mergeInterval(value?:number){
  return typeof value==='number'&&intervals.includes(value)?value:50
}
const ids=new WeakMap<Sample,string>()
const waits=new WeakMap<Sample,string>()
function identity(e:Sample,cache:WeakMap<Sample,string>){
  let id=cache.get(e)
  if(!id){id=crypto.randomUUID();cache.set(e,id)}
  return id
}
export type Sample={at:number;type:'down'|'up'|'move'|'wheel'|'pause'|'pointerCancel';key?:string;point?:string;delta?:number;horizontal?:boolean}
export function arrange(samples:Sample[],spacing:number,track:boolean){
  const completed:{at:number;end:number;step:Step;event:Sample}[]=[]
  const pressed=new Map<string,Sample>()
  let discarded=0,last=-Infinity
  for(const e of samples){
    const key=e.key??''
    if(e.type==='pause'){discarded+=pressed.size;pressed.clear();last=-Infinity;continue}
    if(e.type==='pointerCancel'){
      for(const [button,down] of pressed)if(down.point){pressed.delete(button);discarded++}
      last=-Infinity
      continue
    }
    if(e.type==='down'){if(!pressed.has(key))pressed.set(key,e);continue}
    const id=identity(e,ids)
    if(e.type==='up'){
      const start=pressed.get(key)
      if(!start)continue
      pressed.delete(key)
      const duration=String(Math.min(5000,Math.max(1,e.at-start.at)))
      const step:Step=start.point?{id,kind:e.point===start.point?'click':'drag',value:start.point,end:e.point,button:key,duration}:
        {id,kind:key.startsWith('Pad.')?'pad':key.includes('+')?'chord':'press',foreground:key.includes('+'),value:key,duration}
      completed.push({at:start.at,end:e.at,step,event:e})
    }
    if(e.type==='wheel')completed.push({at:e.at,end:e.at,event:e,step:{id,kind:'scroll',value:e.point!,delta:String(e.delta),horizontal:e.horizontal}})
    if(track&&e.type==='move'&&e.at-last>=spacing&&![...pressed.values()].some(v=>v.point)){
      last=e.at
      completed.push({at:e.at,end:e.at,event:e,step:{id,kind:'move',value:e.point!}})
    }
  }
  completed.sort((a,b)=>a.at-b.at)
  const steps:Step[]=[]
  let end=completed[0]?.at??0
  for(const op of completed){
    if(op.at-end>=spacing)steps.push({id:identity(op.event,waits),kind:'wait',value:String(op.at-end)})
    steps.push(op.step)
    end=Math.max(end,op.end)
  }
  return {steps,discarded:discarded+pressed.size}
}
