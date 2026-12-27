// Only saved macro nodes use this contract. Permission requests always use
// the full definition on the original tool spec.
export const savedDefinition=spec=>spec.macroDefinition||spec.definition

export function currentDefinition(node,spec){
  return node.definition===spec.definition||
    (typeof spec.macroDefinition==='string'&&spec.macroDefinition.length>0&&node.definition===spec.macroDefinition)
}

export function sameDefinition(node,spec){
  if(currentDefinition(node,spec))return true
  // Host-audited aliases cover only the original argument surface.
  if(!spec.previousDefinition)return false
  const previous=node.definition===spec.previousDefinition||spec.additionalPrevious?.includes(node.definition)||
    (node.definition==null&&spec.previousFields)
  if(!previous||!node.args||Object.hasOwn(node.args,'desktop'))return false
  return !spec.previousFields||Object.keys(node.args).every(key=>spec.previousFields.includes(key))
}

export const offerDefinition=(node,spec)=>!currentDefinition(node,spec)&&
  (!!spec.previousFields||!sameDefinition(node,spec))
