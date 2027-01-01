// Each group is a complete UI action. Partial providers keep the basic
// editor and unrelated actions, including local AI-independent inspection.
export const optionalOperations=Object.freeze(Object.fromEntries(Object.entries({
  catalog:['catalog'],versions:['versions','version','restore'],
  recording:['record','windows'],
  recordingDrafts:['recordingDrafts','prepareRecordingDraft','commitRecordingDraft'],
  windowPicker:['windows'],controlPicker:['windows','controls'],locate:['locate'],
  filePicker:['file'],imagePicker:['image'],debug:['debug'],repair:['repair'],pause:['pause'],
  importPackage:['importPackage'],legacy:['importPackage','decodeLegacy'],
  imageVersion:['prepareImageVersion','imageInventory'],importImages:['importPackage','prepareImages'],exportPackage:['exportPackage'],exportAction:['exportAction'],
  calendar:['calendar'],automation:['prepareAutomation','commitAutomation'],
  operationEvidence:['operationEvidence'],recentOperations:['recentOperations','operationEvidence'],
  stepOperations:['stepOperations','operationEvidence'],
  editTrust:['permission'],refreshTrust:['refreshPermissions']
}).map(([name,ops])=>[name,Object.freeze(ops)])))

const needsDesktop={
  recording:['input.recording','window.automation'],windowPicker:['window.automation'],
  controlPicker:['window.automation'],locate:['window.automation'],
  imagePicker:['file.dialog'],filePicker:['file.dialog']
}

export function macroFeatures(service,platform){
  const available=new Set(platform?.desktop??[])
  const actions=Object.fromEntries(Object.entries(optionalOperations).map(([feature,methods])=>
    [feature,(needsDesktop[feature]??[]).every(cap=>available.has(cap))&&methods.every(method=>service.supports(method))]))
  return Object.freeze({...actions,targets:available.has('window.automation'),capture:available.has('screen.capture')})
}
