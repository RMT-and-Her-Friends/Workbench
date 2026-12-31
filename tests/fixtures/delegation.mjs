// Loaded as a separate process by the headless and WebView2 suites.
import {serve} from './service.mjs'

await serve('relay',1,ctx=>ctx.register('save',async(params,{delegate,emit})=>{
  const denied=action=>action().then(()=>false,()=>true)
  if(!await denied(()=>ctx.tools.entries('send')))throw Error('ambient batch')
  if(!await denied(()=>ctx.tools.status('send','a'.repeat(32))))throw Error('raw receipt')
  params.text='new target'
  if(await delegate()!==null)throw Error('unexpected private result')
  if(!await denied(delegate))throw Error('used twice')
  emit('private',{preview:'local-only',ticket:'private-ticket'})
}))
