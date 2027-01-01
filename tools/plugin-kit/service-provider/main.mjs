// SPDX-License-Identifier: MPL-2.0
export function activate(ctx){
  const source='north'
  let count=0
  ctx.register('read',()=>source+'-'+(++count))
}
