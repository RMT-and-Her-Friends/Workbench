// SPDX-License-Identifier: MPL-2.0
export function activate(ctx){
  ctx.tools.register('unique_lines',({text})=>{
    const lines=text.split(/\r\n?|\n/).map(line=>line.trim()).filter(Boolean)
    return [...new Set(lines)].join('\n')
  })
}
