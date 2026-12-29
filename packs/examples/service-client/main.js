export async function activate(ctx){
  const echo=await ctx.services.discover('echo',1)
  const button=ctx.views.h('button','','测试服务')
  button.dataset.role='echo-test'
  let count=0
  echo.on('received',({text})=>{
    button.dataset.events=String(++count)
    button.title=text
  })
  button.onclick=async()=>{
    try{button.textContent=(await echo.call('say',{text:'服务已响应'})).text}
    catch(e){ctx.notify(e.detail||e.message)}
  }
  ctx.views.mount('titlebar',button)
}
