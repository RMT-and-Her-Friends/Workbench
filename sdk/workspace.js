// SPDX-License-Identifier: MPL-2.0
// Frame-local workspace.v3 bindings. The SDK sets up context and transport.
// Optional UI exports are supplied by the plugin's own setup module.
export let confirmAction,detail,find,glyph,notify,role,tool
export let contextFor,publishCatalog,Failure,security,sessionButton,scoped
export let catalog,pluginsByName,policyItems,policySources,policyHelp,policyModes
export let savePolicy,policySelect,serverList,servers,openPluginUpdates
export let dismissOverlay,insideSide,openSide,revealGroup,selectPanel,side,sideContext

const bindings=Object.create(null)
export function connectWorkspace(api){
  Object.assign(bindings,api)
  ;({
    confirmAction,detail,find,glyph,notify,role,tool,
    contextFor,publishCatalog,Failure,security,sessionButton,scoped,
    catalog,pluginsByName,policyItems,policySources,policyHelp,policyModes,
    savePolicy,policySelect,serverList,servers,openPluginUpdates,
    dismissOverlay,insideSide,openSide,revealGroup,selectPanel,side,sideContext
  }=bindings)
}
