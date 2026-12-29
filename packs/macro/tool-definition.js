// Macro bindings are versioned independently from tool access approvals.
const parts=({plugin,server,rawName})=>[plugin,server,rawName]
export const toolIdentity=tool=>JSON.stringify(parts(tool))

// Preserve ordinary model-facing names. Escape each component before joining
// so a slash inside a server or action cannot move the component boundary.
export const actionKey=tool=>parts(tool).map(s=>
  (s??'').replaceAll('%','%25').replaceAll('/','%2F')).join('/')

// Only saved macro nodes use this contract. Permission requests always use
// the full definition on the original tool spec.
export const savedDefinition=spec=>spec.macroDefinition||spec.definition

export function currentDefinition(node,spec){
  const saved=node.definition
  if(typeof saved!=='string'||!saved)return false
  if(saved===spec.macroDefinition)return true
  // Neither the approval fingerprint nor v1 includes these execution hints.
  const hint=spec.macro
  if(spec.group==='external'&&(hint?.condition!=null||hint?.trigger?.mode!=null||
    hint?.locator?.space!=null||hint?.refreshWindows===true))return false
  if(saved===spec.definition||saved===spec.equivalentMacroDefinition)return true
  if(Array.isArray(spec.compatibleMacroDefinitions)&&spec.compatibleMacroDefinitions.includes(saved))return true
  // v1 could not distinguish a normal write from a destructive one.
  return saved===spec.legacyDefinition&&spec.localOnly===true&&
    (spec.readOnly===true||(spec.group!=='external'&&typeof spec.previousDefinition==='string'))
}

export function sameDefinition(node,spec){
  if(currentDefinition(node,spec))return true
  if(!node.definition&&(spec.group==='external'||node.kind==='flow'))return false
  // Host-audited aliases cover only the original argument surface.
  if(!spec.previousDefinition)return false
  const previous=node.definition===spec.previousDefinition||spec.additionalPrevious?.includes(node.definition)||
    (node.definition==null&&spec.previousFields)
  if(!previous||!node.args||Object.hasOwn(node.args,'desktop'))return false
  return !spec.previousFields||Object.keys(node.args).every(key=>spec.previousFields.includes(key))
}

// Ordinary bundled steps can predate fingerprints. Detectors, flows and
// external plugins always need a verifiable binding, including on import.
export function bindingIssue(node,spec,role='step'){
  if(role==='implicit')return ''
  if(!!spec.flow!==(node.kind==='flow'))return '定义已变更'
  if(node.definition==null&&role==='step'&&node.kind==='tool'&&
      spec.group!=='external'&&!spec.previousFields)return ''
  if(role!=='step'&&!node.definition)return '定义已变更'
  const compatible=role==='locator'?currentDefinition:sameDefinition
  return compatible(node,spec)?'':'定义已变更'
}

export const offerDefinition=(node,spec)=>!currentDefinition(node,spec)&&
  (!!spec.previousFields||!sameDefinition(node,spec))
