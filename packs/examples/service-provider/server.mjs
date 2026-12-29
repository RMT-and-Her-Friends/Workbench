import {serve} from './service.mjs'
import {setTimeout as delay} from 'node:timers/promises'
await serve('echo',1,ctx=>{
  ctx.register('say',async({text,wait=0},{signal,emit})=>{
    await delay(Math.min(wait,60000),undefined,{signal})
    emit('received',{text})
    return {text}
  })
})
