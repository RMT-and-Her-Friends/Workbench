// Group actions take a snapshot of the current catalog. A refresh must never
// opt a chat into newly installed tools, skills or external services.
export function presetGroups(items,source) {
  const groups = new Map()
  for (const item of items) {
    if (item.blocked || item.group === 'external' || item.group === 'skill' || item.policyScopes&&!item.policyScopes.includes(source)) continue
    if (!groups.has(item.group)) groups.set(item.group,[])
    groups.get(item.group).push(item.name)
  }
  return groups
}

// Without a previous selection the switch is a picker, not a preset.
export function toggleSelection(prefs) {
  return prefs.names.length ? {...prefs,enabled:!prefs.enabled} : null
}

export function editSelection(selected,names,checked) {
  const next = new Set(selected)
  for (const name of names) {
    if (checked) next.add(name)
    else next.delete(name)
  }
  return {enabled:next.size > 0,names:[...next]}
}
