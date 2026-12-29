// SPDX-License-Identifier: MPL-2.0
// Public workspace.v2 bindings, local to the current plugin frame. Loading this module never touches a document or a sidebar.
export let confirmAction,detail,find,glyph,notify,reviewAction,role,tool
export let contextFor,publishCatalog,Failure,security,sessionButton,help,scoped
export let catalog,macroFlows,macroOnly,macroPolicies,manualSkills,pluginsByName
export let policyLibrary,policySelect,serverList,servers,openPluginUpdates
export let dismissOverlay,insideSide,openSide,revealGroup,selectPanel,side,sideContext

const bindings=Object.create(null)
export function connectWorkspace(api){
  Object.assign(bindings,api)
  ;({
    confirmAction,detail,find,glyph,notify,reviewAction,role,tool,
    contextFor,publishCatalog,Failure,security,sessionButton,help,scoped,
    catalog,macroFlows,macroOnly,macroPolicies,manualSkills,pluginsByName,
    policyLibrary,policySelect,serverList,servers,openPluginUpdates,
    dismissOverlay,insideSide,openSide,revealGroup,selectPanel,side,sideContext
  }=bindings)
}
