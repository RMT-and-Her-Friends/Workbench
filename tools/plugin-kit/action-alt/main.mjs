// SPDX-License-Identifier: MPL-2.0
export function activate(ctx){
  ctx.tools.register('label',({prefix='',text})=>{
    const value=prefix+text.trim()
    return {content:[{type:'text',text:value}],structuredContent:{value,source:ctx.id}}
  })
}
