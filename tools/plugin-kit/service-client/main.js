// SPDX-License-Identifier: MPL-2.0
export async function activate(ctx){
  const button=ctx.views.h('button','','读取 · '+ctx.id)
  button.dataset.role='read-'+ctx.id
  const settings='插件中心 → 服务提供方'

  async function discover(){
    const meter=await ctx.services.discover('meter',1)
    if(!meter||meter.publisher!=='sample.lab'||meter.contractId!=='meter'||meter.version!==1||
       meter.registration!=='verified'||!meter.supports('read'))throw Error('请核对服务契约和读取权限。')
    button.title=ctx.id+' → '+meter.providerName+'\nsample.lab / meter v1\n注册结构已核对 · read\n安装修订　'+meter.provider+'\n'+settings
    return meter
  }

  function retry(){
    button.textContent='重试读取'
    button.title=ctx.id+' · 请在'+settings+'核对绑定、契约和读取权限。'
  }

  try{await discover()}catch{retry()}
  button.onclick=async()=>{
    if(button.disabled)return
    button.disabled=true
    button.textContent='读取中'
    try{
      const meter=await discover()
      const result=await meter.call('read',{})
      if(typeof result!=='string'||!result.trim())throw Error('读数无效。')
      button.title+='\n本次读数　'+result
      button.textContent='读取已验证 · '+result.slice(0,24)
    }catch{retry()}
    finally{button.disabled=false}
  }
  ctx.views.mount('titlebar',button)
}
