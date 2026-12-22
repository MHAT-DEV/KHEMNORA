// Vocabulary for the goal-based information architecture, live sync,
// dialogs, toasts and the redesigned knowledge workflow.
export const redesign = {
  // Live synchronization.
  "sync.status.connecting": "Connecting…",
  "sync.status.live": "Live",
  "sync.status.offline": "Offline",
  "sync.status.connecting.hint": "Checking the knowledge space for changes.",
  "sync.status.live.hint":
    "Changes from this app, the CLI, external AI tools and indexing appear automatically.",
  "sync.status.offline.hint":
    "The knowledge space is not reachable right now. Views keep the last data and retry automatically.",

  // Navigation and page groups.
  "nav.group.workspace": "Workspace",
  "nav.group.system": "System",
  "nav.skipToContent": "Skip to content",
  "nav.home": "Home",
  "nav.connections": "Connections",
  "knowledge.tab.memories": "Memories",
  "knowledge.tab.spaces": "Spaces",
  "knowledge.tab.documents": "Documents",
  "knowledge.tab.projects": "Projects",
  "knowledge.tab.quality": "Quality",
  "search.tab.search": "Search",
  "search.tab.context": "Context builder",
  "activity.tab.recent": "Recent changes",
  "activity.tab.audit": "System activity",

  // Settings sections by purpose.
  "settings.tab.general": "General",
  "settings.tab.appearance": "Language & appearance",
  "settings.tab.storage": "Knowledge storage",
  "settings.tab.security": "Security & encryption",
  "settings.tab.backup": "Backup & recovery",
  "settings.tab.updates": "Updates",
  "settings.tab.connections": "External AI connections",
  "settings.tab.advanced": "Advanced & diagnostics",
  "settings.security.description":
    "The knowledge space is protected by the operating system credential store. Encryption, key rotation and recovery are managed by the CLI so a lost key can never be hidden behind a button.",
  "settings.security.encrypted": "Encryption",
  "settings.security.encryptedYes": "Encrypted",
  "settings.security.encryptedNo": "Not encrypted",
  "settings.security.hint":
    "Use the CLI for encrypting, rotating keys and recovery. The desktop only reports the current state.",
  "settings.backup.description":
    "Backups are consistent snapshots of the knowledge space. Keep one outside this computer.",
  "settings.backup.none": "No backup found next to the knowledge space.",
  "settings.backup.list": "Available backups",
  "settings.backup.size": "{size} KB",
  "settings.backup.hint":
    "Create and restore backups with the CLI. Restoring replaces the current knowledge space and requires confirmation.",
  "settings.general.description":
    "Preferences that apply to this installation of the desktop app.",
  "settings.updates.recoveryTitle": "If something goes wrong",
  "settings.updates.recoveryDescription":
    "Keep a backup outside this computer. The CLI can inspect and restore a damaged knowledge space with `khem recovery status` and `khem recovery diagnose`.",
  "settings.about.description": "Version, license and supported platforms.",

  // Shared interaction vocabulary.
  "common.filters": "Filters",
  "common.clear": "Clear",
  "common.copy": "Copy",
  "common.copied": "Copied",
  "common.copyFailed": "Could not copy. Select the text and copy it manually.",
  "common.retry": "Retry",
  "common.reload": "Reload",
  "common.moreOptions": "More options",
  "common.optional": "Optional",
  "common.requiredFields": "Fill the required fields first.",
  "toast.dismiss": "Dismiss notification",

  // Knowledge workflow.
  "memories.capture": "Add knowledge",
  "memories.captureTitle": "Add knowledge",
  "memories.discardTitle": "Discard unsaved changes?",
  "memories.discardDescription": "What you typed in this window will be lost.",
  "memories.discardConfirm": "Discard",
  "memories.captureDescription":
    "Write what you want to remember. Everything else is optional.",
  "memories.contentPlaceholder":
    "For example: The release key rotates every 90 days.",
  "memories.edit": "Edit",
  "memories.editTitle": "Edit knowledge",
  "memories.editDescription":
    "Saving creates a new revision; the previous version is kept.",
  "memories.saved": "Knowledge saved.",
  "memories.delete": "Delete permanently",
  "memories.deleteTitle": "Delete this knowledge permanently?",
  "memories.deleteDescription":
    "This cannot be undone. The memory, its evidence and its revision history are removed. Archive instead if you may need them.",
  "memories.deleteConfirm": "Delete permanently",
  "memories.deleted": "Knowledge deleted.",
  "memories.archiveTitle": "Archive this knowledge?",
  "memories.archiveDescription":
    "Archived knowledge stays in the library and can be restored. It is hidden from active views.",
  "memories.conflictTitle": "A newer revision exists",
  "memories.conflictDescription":
    "Another process saved this knowledge while you were editing. Your text is kept below. Reload to see the newer version, or copy your text first.",
  "memories.reload": "Reload",
  "memories.provenance": "Where this came from",
  "memories.history": "History",
  "memories.details": "Details",
  "memories.noSelection": "Select knowledge to see its details.",
  "memories.detailPanelTitle": "Knowledge details",
  "memories.moreOptions": "More options (tags, scores, anchors)",
  "memories.openDetails": "Open details",
  "memories.filterHint": "Filter the library",

  "knowledge.formDescription":
    "Paste or write the source text. The document keeps its full content.",

  // Search freshness.
  "search.staleResults": "Knowledge changed since these results were calculated.",
  "search.runAgain": "Search again",

  // External connection dialogs.
  "mcp.clients.newClient": "New connection",
  "mcp.clients.createTitle": "Create a connection credential",
  "mcp.clients.createDescription":
    "Name the external AI tool and grant only what it needs.",
  "mcp.clients.editTitle": "Edit permissions",
  "mcp.clients.editDescription":
    "Changes apply the next time the tool connects.",
  "mcp.clients.revokeTitle": "Revoke this connection?",
  "mcp.clients.revokeDescription":
    "The credential stops working immediately. The tool must be configured with a new credential to reconnect.",
  "mcp.clients.rotateTitle": "Replace this credential?",
  "mcp.clients.rotateDescription":
    "A new secret is generated and the old one stops working immediately.",
  "mcp.clients.revokedToast": "Connection revoked.",
  "mcp.token.dialogTitle": "Connection credential created",
  "mcp.token.oneTime":
    "This credential is shown once. Copy it now and store it securely.",

  // Desktop window chrome.
  "titlebar.search": "Search knowledge",
  "window.controls": "Window controls",
  "window.minimize": "Minimize",
  "window.maximize": "Maximize",
  "window.restore": "Restore",
  "window.close": "Close",
  "window.closeTitle": "Close with unsaved changes?",
  "window.closeDescription":
    "{count} editor(s) have unsaved changes. Closing discards them.",
  "window.closeConfirm": "Discard and close",
  "window.keepEditing": "Keep editing",
  "window.restartTitle": "Restart with unfinished work?",
  "window.restartDescription":
    "{count} editor(s) have unsaved changes. Save them before restarting.",
  "window.restartPending": "Vault operations still running:",
  "window.restartPendingHint":
    "A vault operation is still running. Wait for it to finish before restarting.",
  "window.restartDiscard": "Restart without saving",
  "window.restartSave": "Save and restart",
  "window.restartSaving": "Saving…",
  "window.restartSaveFailed": "Could not save: {error}",
  "nav.collapse": "Collapse navigation",
  "nav.expand": "Expand navigation",

  // Motion preference.
  "settings.motion.title": "Motion",
  "settings.motion.description":
    "Animations are short and never delay an action. Reduce them if you prefer.",
  "settings.motion.system": "Follow system",
  "settings.motion.full": "Full",
  "settings.motion.reduced": "Reduced",
  "settings.motion.systemHint": "Use the Windows animation setting.",
  "settings.motion.fullHint": "Show all animations.",
  "settings.motion.reducedHint": "Disable non-essential animations.",

  // Organization: spaces, collections and memberships.
  "org.title": "Spaces & collections",
  "org.newSpace": "New space",
  "org.empty": "No spaces yet",
  "org.emptyHint": "Create a space to group knowledge by work or topic.",
  "org.newCollection": "New collection",
  "org.rename": "Rename",
  "org.archive": "Archive",
  "org.restore": "Restore",
  "org.move": "Move",
  "org.delete": "Delete",
  "org.spaceCreated": "Space created.",
  "org.spaceRenamed": "Space renamed.",
  "org.collectionCreated": "Collection created.",
  "org.collectionRenamed": "Collection renamed.",
  "org.updated": "Organization updated.",
  "org.deleted": "Organization deleted. Knowledge was kept.",
  "org.moved": "Collection moved.",
  "org.createSpaceTitle": "Create a knowledge space",
  "org.renameSpaceTitle": "Rename space",
  "org.createCollectionTitle": "Create a collection",
  "org.renameCollectionTitle": "Rename collection",
  "org.nestedHint": "It will be nested inside the selected collection.",
  "org.rootHint": "It will sit at the top level of the space.",
  "org.spaceName": "Space name",
  "org.collectionName": "Collection name",
  "org.description": "Description",
  "org.moveTitle": "Move collection",
  "org.moveHint": "Pick a destination space and position. The knowledge inside does not change.",
  "org.destinationSpace": "Destination space",
  "org.parentCollection": "Parent collection",
  "org.root": "Space root",
  "org.deleteSpaceTitle": "Delete this space?",
  "org.deleteSpaceDescription":
    "The collections and memberships of \"{name}\" are removed. The knowledge itself is kept.",
  "org.deleteCollectionTitle": "Delete this collection?",
  "org.deleteCollectionDescription":
    "The memberships of \"{name}\" are removed. The knowledge is kept and stays in its other collections.",
  "org.itemCount": "{count} items",
  "org.addKnowledge": "Add knowledge",
  "org.collectionEmpty": "This collection is empty",
  "org.collectionEmptyHint": "Add knowledge from the library, or move items here.",
  "bulk.selectAll": "Select all",
  "bulk.selected": "{count} selected",
  "bulk.primary": "Set main location",
  "bulk.remove": "Remove from collection",
  "bulk.clear": "Clear selection",
  "bulk.selectItem": "Select {title}",
  "org.primaryBadge": "Main location",
  "org.removed": "Removed from the collection.",
  "org.primarySet": "Main location updated.",
  "org.added": "Added to the collection.",
  "org.addTitle": "Add knowledge to a collection",
  "org.addHint":
    "One knowledge item can be in many collections without being copied.",
  "org.add": "Add",
  "org.pickMemory": "Knowledge",
  "org.makePrimary": "Set as main location",
  "org.removeTitle": "Remove the selected items?",
  "org.removeDescription":
    "{count} items leave this collection. They stay in the library and in other collections.",
  "org.itemDetail": "Item details",
  "org.spaceHint": "Select a collection on the left to see its contents.",
  "org.collections": "Collections",
  "org.items": "Items",
  "org.selectCollectionTitle": "Select a collection",
  "org.selectCollectionHint": "A collection's contents appear here.",
  "org.membershipTitle": "Organization",
  "org.addToCollection": "Add to collection",
  "org.noMemberships": "Not in any collection.",
  "org.setPrimary": "Make main",
  "org.remove": "Remove",
  "org.pickCollection": "Collection",
  "org.noCollections": "No collections exist yet",
  "org.noCollectionsHint":
    "Open Knowledge → Spaces to create a space and a collection first.",

  // Tags.
  "tags.title": "Tags",
  "tags.empty": "No tags yet",
  "tags.emptyHint": "Tags appear when knowledge is tagged.",
  "tags.unused": "unused",
  "tags.usage": "{count} memories",
  "tags.rename": "Rename",
  "tags.merge": "Merge",
  "tags.delete": "Delete",
  "tags.renameTitle": "Rename tag",
  "tags.mergeTitle": "Merge tag",
  "tags.renameHint": "The new name applies to every memory that carries this tag.",
  "tags.mergeHint":
    "\"{from}\" is merged into another tag. The memories themselves do not change.",
  "tags.newName": "New name",
  "tags.mergeInto": "Merge into",
  "tags.mergeIntoHint": "Type the target tag name.",
  "tags.deleteTitle": "Delete this tag?",
  "tags.deleteDescription":
    "The tag \"{name}\" is removed from every memory. The memories are kept.",
  "tags.renamed": "Tag renamed.",
  "tags.merged": "Tag merged.",
  "tags.deleted": "Tag deleted.",

  // Saved views.
  "views.title": "Saved views",
  "views.empty": "No saved views.",
  "views.apply": "Apply this view",
  "views.save": "Save view",
  "views.saveTitle": "Save the current filters",
  "views.saveHint": "The view stores these filters and can be applied later.",
  "views.name": "View name",
  "views.currentFilters": "Current filters",
  "views.invalid": "This saved view was made by a newer version and cannot be applied.",
  "views.saved": "View saved.",
  "views.deleted": "View deleted.",
  "views.delete": "Delete view",
  "views.deleteNamed": "Delete view {name}",
  "views.deleteTitle": "Delete this saved view?",
  "views.deleteDescription":
    "\"{name}\" is removed. The knowledge it filtered is not affected.",

  // Relationship provenance.
  "graph.relationship.origin": "Origin",
  "graph.relationship.evidence": "evidence",
  "graph.relationship.remove": "Remove relationship",
  "graph.relationship.deleted": "Relationship removed.",
  "graph.relationship.deleteTitle": "Remove this relationship?",
  "graph.relationship.deleteDescription":
    "The connection between the two entities is deleted. The entities and their knowledge are kept.",
  "graph.origin.user": "user",
  "graph.origin.agent": "agent",
  "graph.origin.system": "system",
  "graph.origin.suggested": "suggested",
  "graph.origin.evidence": "evidence",
  "graph.origin.unknown": "origin not recorded",
} as const;
