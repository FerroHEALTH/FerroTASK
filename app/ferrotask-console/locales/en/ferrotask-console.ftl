# SPDX-FileCopyrightText: Cadasto B.V.
# SPDX-License-Identifier: BUSL-1.1
#
# The words of the FerroTASK operator console, in English, the reference
# catalog.

# The marks a number is grouped and written with in this language.
number-group = ,
number-decimal = .

# `FerroTASK`, the product.
product = FerroTASK
# `Console`, the accented word of the lockup.
console-word = Console
# The console's name in the footer and the titles.
console-name = FerroTASK Console
# The name of the brand's accent, which the theme cards name.
accent = Emerald
# The link to the documentation on the sign-in card.
documentation = Documentation

# The navigation's name.
nav-label = Console
# The group of the pages of running work.
nav-run = Run
# The group of the pages of configuration.
nav-configure = Configure
# The group of the definitions area's pages.
nav-definitions = Definitions
# The operator's name when the provider gave none.
operator-unnamed = Operator
# The line under the operator's name in the menu.
menu-line = Signed in to the FerroTASK Console
# Your preferences, the page's title.
preferences = Your preferences

# The instances page.
instances = Instances
# The line under the instances page's title.
instances-lead = The work plan executions FerroTASK runs, by their own uid, opening on those that need attention.
# The accessible name of the instances pager.
instances-pager = Instances pages
# The rows of the instances listing.
noun-executions = { $count ->
    [one] execution
   *[other] executions
}
    .empty = No executions
    .opening = Executions
# The rows of a history listing.
noun-events = { $count ->
    [one] event
   *[other] events
}
    .empty = No events
    .opening = Events
# The accessible name of the listing's views.
instances-views = Views of the executions
# The view of the executions that need attention.
view-attention = Needs attention
# The view of the active executions.
view-active = Active
# The view of the ended executions.
view-ended = Ended
# The view of every execution.
view-every = All
# The count of the executions that need attention.
count-attention = { $count } need attention
# The count of the active executions.
count-active = { $count } active
# The count of the ended executions, since an instant.
count-ended = { $count } ended since { $since }
# What the ended view counts and lists.
ended-count-since = The tab counts the executions ended since { $since }; the list holds every ended execution.
# The empty view of the executions that need attention.
no-attention = No execution needs attention.
# The empty view of the active executions.
no-active = No execution is active.
# The empty view of the ended executions.
no-ended = No execution has ended.
# The empty instances listing.
no-executions = No execution has this status.
# The status filter's label.
filter-status = Status
# The status filter's choice of every status.
every-status = Every status
# The status filter's submit.
filter-apply = Show
# The column of an execution's uid.
column-execution = Execution
# The column of a definition.
column-definition = Definition
# The column of a status.
column-status = Status
# The column of a creation time.
column-created = Created

# The line under an execution's title.
execution-lead = Runs { $definition }. No subject, EHR, owner, performer or value is shown.
# The card of an execution's own record.
execution-record = Execution record
# The disclosure of an execution's records, collapsed.
execution-records = Execution records
# The banner's heading.
attention-title = Needs attention
# The banner's line of an execution that failed.
attention-execution-failed = The execution failed.
# The banner's line of an item open past its due time.
attention-overdue = { $item }, execution { $number }, is open past its due time { $due }.
# The banner's line of an item that failed with no retry.
attention-failed = { $item }, execution { $number }, failed and no retry answers it.
# The banner when the records do not read.
attention-unreadable = What needs attention cannot be told: the execution holds a state or a time the Task Planning draft does not define.
# The history panel when its read was refused.
history-refused = The history could not be read.
# The activation time of an execution.
activation-time = Activated
# The timeline origin of an execution.
timeline-origin = Timeline origin
# The termination time of an execution.
termination-time = Terminated
# The execution an execution replaces.
replaces = Replaces
# The execution that replaced an execution.
replaced-by = Replaced by
# The link to an execution's history.
show-history = The whole history
# The table of task plan executions.
plan-executions = Plan executions
# The empty table of task plan executions.
no-plan-executions = No plan has started.
# The column of a plan.
column-plan = Plan
# The column of an execution number.
column-execution-number = Execution number
# The column of what started a plan.
column-started-by = Started by
# The column of a start time.
column-start = Started
# The column of an end time.
column-end = Ended
# The table of item executions.
item-executions = Item executions
# The empty table of item executions.
no-item-executions = No item has an execution.
# The column of an item.
column-item = Item
# The column of an item's kind.
column-kind = Kind
# The column of a state.
column-state = State
# The column of an iteration.
column-iteration = Iteration
# The column of a priority.
column-priority = Priority
# The column of a chosen branch.
column-chosen-branch = Chosen branch
# The column of added items.
column-added-items = Added items
# The column of an item's times.
column-times = Times
# The column of the uids an item links.
column-links = Links
# A task item.
kind-task = Task
# A group item.
kind-group = Group
# An item's available time.
time-available = Available { $value }
# An item's earliest start.
time-earliest-start = Earliest start { $value }
# An item's due time.
time-due = Due { $value }
# An item's start time.
time-started = Started { $value }
# An item's end time.
time-ended = Ended { $value }
# The plan execution an item belongs to.
link-plan-execution = Plan execution { $value }
# The group an item sits in.
link-parent = In group { $value }
# The execution an item retries.
link-retry-of = Retries { $value }
# The execution a hand-off item started.
link-started-execution = Started execution { $value }
# The table of proposals.
proposals = Proposals
# The empty table of proposals.
no-proposals = No move waits or waited for a person.
# The table of holds.
holds = Holds
# The empty table of holds.
no-holds = No task is or was held.
# The column of a transition.
column-transition = Transition
# The column of a hold's cause.
column-cause = Cause
# The column of a hold's outcome.
column-outcome = Outcome
# A record's creation time.
time-created = Created { $value }
# When a proposal was decided.
time-decided = Decided { $value }
# When a hold ends by itself.
time-hold-until = Until { $value }

# The history page.
history = History
# The accessible name of the history pager.
history-pager = History pages
# The empty history.
no-events = The history holds no event on this page.
# The column of a sequence number.
column-sequence = Sequence
# The column of an event's class.
column-class = Class
# The column of a verb.
column-verb = Verb
# The column of a time.
column-time = Time
# The column of a target.
column-target = Target
# The column of the kind of input that caused an event.
column-source = Source
# The event of a subject whose key an erasure destroyed.
event-erased = Erased

# The settings page.
settings = Settings
# The line under the settings page's title.
settings-lead = The runtime settings, each group with its version and whether it holds its default.
# The table of settings groups.
settings-groups = Settings groups
# The card of who may change what (docs/architecture.md section 25.11).
settings-rights = Who may change what
# How an operational change takes effect.
rights-operational-name = At once, by one administrator
# The operational changes.
rights-operational = journal, limits, worklist, the default language and a client's card language.
# How a change in the safe direction takes effect.
rights-safe-name = At once, by one administrator or clinical approver
# The changes in the safe direction.
rights-safe = Turning unattended_clinical off, or removing a trusted client, key or external system.
# How a security change takes effect.
rights-security-name = When a second administrator approves
# The security changes.
rights-security = cds_clients when it adds a client or a key or widens an allow-list, cdr, systems and roles.
# How a clinical safety change takes effect.
rights-clinical-name = When a clinical approver or a second administrator approves
# The clinical safety changes.
rights-clinical = terminology, the time zone and automation.
# How turning `unattended_clinical` on takes effect.
rights-unattended-name = When a clinical approver approves
# The change that turns `unattended_clinical` on.
rights-unattended = Turning unattended_clinical on.
# How a privacy change takes effect.
rights-privacy-name = When the privacy officer approves
# The privacy changes.
rights-privacy = retention and decision_record.
# The rule every approval keeps.
rights-note = Nobody approves a change they proposed. The server decides the class of each change, and the journal records every proposal, approval, refusal and withdrawal.
# The column of a group.
column-group = Group
# The column of a version.
column-version = Version
# The column of whether a group holds its default.
column-default = Default
# The column of a group's open change requests.
column-open-requests = Open change requests
# A group that holds its default.
holds-default = Holds its default
# A group changed from its default.
changed-from-default = Changed
# A group whose value does not read as its schema.
value-unread = Does not read as its schema
# The table and card of open change requests.
change-requests = Change requests
# No open change request.
no-change-requests = No change request is open.
# The column of a change request.
column-change-request = Change request
# The column of the version a change replaces.
column-replaces = Replaces
# The column of a proposer.
column-proposer = Proposed by
# The note that a list shows its first entries alone.
first-only = Only the first { $count } are shown.
# The first-start card.
first-start = First start
# The first-start card's lead.
first-start-lead = No role names an operator yet. Name the claim of the operator role to open the instance pages.
# The operator claim field.
operator-claim = Operator claim
# The operator claim field's help.
operator-claim-help = The role claim an operator's token carries.
# A first-start form with no claim.
claim-required = Name the claim of the operator role.
# The line under a group's title.
group-lead = One settings group, its value and its open change requests.
# The schema version of a value.
schema-version = Schema version
# The current value.
current-value = Current value
# The propose card.
propose-title = Propose a change
# The proposed value field.
proposed-value = Proposed value
# The proposed value field's help.
proposed-value-help = The group's whole value as JSON. A change other than in the safe direction waits for a second person to approve it.
# The propose submit.
propose-change = Propose the change
# The notice of a refused proposal.
proposal-refused = The change was refused. Correct the fields below and propose it again.
# The code of a refused field.
field-refused = Refused
# A version field that does not read.
version-unread = The version is not a number.
# A value that is not JSON.
value-not-json = The value is not JSON.
# A change request card's title.
change-request-title = Change request { $uid }
# The approve submit.
approve = Approve
# The refuse submit.
refuse = Refuse
# The withdraw submit.
withdraw = Withdraw

# The halts page.
halts = Halts
# The line under the halts page's title.
halts-lead = The halt switches and the commit points they hold.
# The switches card.
switches = Switches
# The global halt.
global-halt = Global halt
# Safe mode.
safe-mode = Safe mode
# A switch that is on.
halt-on = On
# A switch that is off.
halt-off = Off
# The submit that lifts the global halt.
lift-global = Lift the global halt
# The submit that lifts safe mode.
lift-safe-mode = Lift safe mode
# The table of halted artefacts.
artefact-halts = Halted artefacts
# No halted artefact.
no-artefact-halts = No artefact is halted.
# The column of an artefact.
column-artefact = Artefact
# The column of a lift form.
column-lift = Lift
# The submit that lifts an artefact's halt.
lift = Lift
# The declared id field.
declared-id = Declared id
# The reason field.
reason = Reason
# The table of held commit points.
held-commits = Held commit points
# No held commit point.
no-held-commits = No commit point is held.
# The column of a held point's number on the page.
column-point = Point
# The column of a CDR status.
column-cdr-status = CDR status
# The column of a refusal class.
column-refusal-class = Refusal class
# The column of a request id.
column-request-id = Request id
# The way from the halts page to the decision on the held points.
decide-held = Release or discard held points on the queues page
# The notice of a refused halt form.
halt-refused = The change was not made. Correct the field below and try again.
# A form with no reason.
reason-required = Give a reason.
# A reason the audit details cannot carry.
reason-unrecordable = Give a reason on one line, in plain ASCII letters, with no double quote.
# A halt naming no known artefact.
no-such-artefact = No artefact has this declared id.
# The action and the title of the halt dialog.
set-halt = Set a halt
# The sentence of the halt dialog.
halt-dialog-message = A halt stops every commit of what it names until it is lifted. The commit points it holds wait for a decision on the queues page.
# The choice of what a halt stops.
halt-scope = What to halt
# The choice of the global halt.
halt-scope-global = Every artefact
# The choice of one artefact's halt.
halt-scope-artefact = One artefact
# The help under the declared id of the artefact to halt.
halt-definition-help = The declared id of the loaded artefact, such as its work plan or decision module.
# The confirm of the halt dialog.
halt-confirm = Set the halt
# A halt of one artefact with no declared id.
declared-id-required = Give the declared id of the artefact to halt.
# A halt that names neither the global halt nor one artefact.
halt-scope-required = Choose what to halt.

# The toast of a change that took effect.
done-applied = The change took effect.
# The toast of a proposed change.
done-proposed = The change waits for a second person to approve it.
# The toast of an approved change.
done-approved = The change is approved and took effect.
# The toast of a refused change.
done-refused = The change request is refused.
# The toast of a withdrawn change.
done-withdrawn = The change request is withdrawn.
# The toast of a value that changed meanwhile.
done-stale = The value changed since the page was drawn. Look at it again before you act.
# The toast of a halt set.
done-halted = The halt is set.
# The toast of a halt lifted.
done-lifted = The halt is lifted.
# The toast of a released point.
done-released = The commit point is released to the commit lane.
# The toast of a discarded point.
done-discarded = The commit point is discarded.
# The toast of a point the CDR already held.
done-committed = The CDR already held this commit, so it is recorded as committed.
# The toast of a commit pending point retried now.
done-retried = The commit point is due now; the commit lane attempts it next.

# The title of the forbidden page.
forbidden-title = You may not see this page
# The body of the forbidden page.
forbidden-body = Your role or your token's scope does not allow this step. Ask an administrator for the role it needs.
# The title of the not-found page.
not-found-title = Nothing here
# The body of a not-found answer from the server.
not-found-body = FerroTASK holds nothing at this address.
# The body of the console's not-found page.
no-such-page = The console has no page at this address.
# The title of an unavailable server.
unavailable-title = FerroTASK cannot answer now
# The body of an unavailable server.
unavailable-body = FerroTASK is unavailable for this step. Try again later.
# The title of a refused call.
refused-title = FerroTASK refused the request
# The body of a refused call.
refused-body = The request was refused. Go back and try again.
# The status line of a refused call.
refused-status = FerroTASK answered { $status }.
# The title of a post whose form the console could not read.
malformed-title = The form could not be read
# The body of a post whose form the console could not read.
malformed-body = The console could not read what the form sent. Go back, reload the page and try again.
# The title of an unreachable server.
unreachable-title = FerroTASK did not answer
# The body of an unreachable server.
unreachable-body = The console could not reach FerroTASK, or its answer did not read.
# The way back to the instances.
back-to-instances = Back to the instances
# The way to the definitions area.
to-definitions = Go to the definitions
# A request from another origin, refused.
foreign-request-refused = The console takes this request only from its own pages.

# The sign-in page's title.
sign-in = Sign in
# The sign-in card's title.
sign-in-title = Sign in to the FerroTASK Console
# The sign-in provider action.
sign-in-with = Sign in with your organisation
# The sign-in provider action while it is on its way.
sign-in-taking = Taking you to sign in
# The sign-in card's caption.
sign-in-caption = The console shows no patient data.
# The sign-in card after a sign-out.
signed-out = You signed out.
# The sign-in card after a session ended.
session-expired = Your session ended. Sign in again to go on.
# The sign-in card when the access token could not be renewed.
token-not-renewed = Your access could not be renewed. Sign in again to go on.
# The sign-in card when no provider is configured.
sign-in-unavailable = Sign-in is not set up on this console.
# A sign-in with no provider configured.
sign-in-not-configured = Sign-in is not set up on this console.
# A callback with no pending sign-in.
no-sign-in-pending = No sign-in is pending. Start again from the sign-in page.
# A callback whose state does not match.
sign-in-state-mismatch = The sign-in did not match the one this browser started. Start again.
# A callback with no code.
redirect-carries-no-code = The provider sent no code. Start again.
# The provider refused the sign-in.
provider-did-not-sign-in = The provider did not sign you in.
# An EHR launch that carries no EHR address or no launch value.
launch-incomplete = The launch carried no EHR address or no launch value. Open the console again from the EHR.
# An EHR launch from an EHR the console does not take a launch from.
launch-not-trusted = The console does not take a launch from this EHR.
# The heading of a sign-in or a launch that stopped.
sign-in-stopped-title = The sign-in stopped
# The way from a stopped sign-in back to the sign-in page.
back-to-sign-in = Back to the sign-in
# The ID Token did not verify.
id-token-did-not-verify = The provider's answer did not pass the console's checks.
# The code exchange did not complete.
sign-in-not-completed = The sign-in could not be completed. Try again.
# The console holds as many sessions as it allows.
sessions-full = The console holds as many sessions as it allows. Try again later.
# The session store could not be read.
session-unreadable = The session could not be read. Sign in again.
# A session that ended.
session-gone = Your session ended.

# The group of the pages that review what was done.
nav-review = Review

# The task definition library, its page's title and navigation entry.
task-definitions = Task definitions
# The line under the task definition library's title.
task-definitions-lead = The task definitions your grant covers, which the tasks of any work plan reference and refine.
# The accessible name of the task definition library's pager.
task-definitions-pager = Task definitions pages
# The rows of the task definition library.
noun-task-definitions = { $count ->
    [one] task definition
   *[other] task definitions
}
    .empty = No task definitions
    .opening = Task definitions
# The find field over the task definition library.
task-definitions-find = Find by identifier or author
# No task definition is loaded.
no-task-definitions = No task definition is loaded. New task definition writes the first.
# No task definition matches the words of the find field.
no-task-definition-matches = No task definition matches these words.
# The notice above a published task definition.
task-definition-published = This version is published and read-only. Edit as a new version starts a development version from it.
# The notice when the class model refuses a loaded task definition.
task-definition-unread = The class model refuses this definition, so its parts are not drawn.
# The card of a task definition's role and instructions.
task-definition-overview = Overview
# The class of task a definition is for.
task-definition-kind = Task kind
# The performer roles a task definition names.
task-definition-role = Role
# The instructions to the performer.
task-definition-instructions = Instructions
# The typical duration of the task.
task-definition-duration = Expected duration
# The More menu of a task definition.s page.
task-definition-more = More
# The link to a task definition.s artefact page, with its approvals and lifecycle.
task-definition-open-artefact = Approvals and lifecycle
# The table of a task definition's parameters.
task-definition-inputs = Inputs
# The column of a parameter's name.
column-input = Input
# The column of a parameter's type.
column-type = Type
# The column that says whether a parameter must be bound.
column-required = Required
# The column of a parameter's description.
column-description = Description
# A parameter that must be bound.
input-required = Required
# A parameter that may be left unbound.
input-optional = Optional
# A task definition with no parameters.
task-definition-no-inputs = It takes no inputs.
# The card of what a task definition records.
task-definition-records = What it records
# The template of the entry a performable task commits.
task-definition-entry = Entry template
# The care step the entry records.
task-definition-transition = Care step
# The data set the performer captures.
task-definition-capture = Captured data set
# The data set shown to the performer.
task-definition-display = Shown data set
# A task definition that records nothing.
task-definition-records-nothing = It records nothing in the EHR.
# The table of the plans that use a task definition.
task-definition-users = Plans that use it
# No loaded plan uses the task definition.
task-definition-no-users = No loaded plan uses this definition.
# The artefacts page.
artefacts = Artefacts
# The line under the artefacts page's title.
artefacts-lead = The work plan definitions, task definitions and decision modules your grant covers, in upload order unless you sort them.
# The accessible name of the artefacts pager.
artefacts-pager = Artefacts pages
# The rows of the artefacts listing.
noun-artefacts = { $count ->
    [one] artefact
   *[other] artefacts
}
    .empty = No artefacts
    .opening = Artefacts
# No artefact.
no-artefacts = No artefact is loaded on this page.
# The column of a declared id.
column-declared-id = Declared id
# The column of a version label.
column-version-label = Version label
# The column of a content hash.
column-content-hash = Content hash
# The column of authors.
column-authors = Authors
# The column of an upload time.
column-uploaded = Uploaded
# A Task Planning work plan.
kind-plan = Work plan
# A Task Planning task definition.
kind-task-definition = Task definition
# A decision module.
kind-module = Decision module
# An artefact not yet approved.
state-draft = Draft
# An approved artefact.
state-approved = Approved
# A retired artefact.
state-retired = Retired
# The line under an artefact's title.
artefact-lead = A version of a work plan, task definition or decision module: its state, approvals, automation and history. A reason a person wrote is not shown.
# The accessible name of the tabs of an artefact's page.
artefact-tabs = Sections of this version
# The tab of an artefact's facts.
tab-overview = Overview
# The tab of an artefact's approval records.
tab-approvals = Approvals
# The tab of an artefact's load report and grants.
tab-automation = Automation
# The tab of an artefact's versions and dated records.
tab-history = History
# The trigger of the More menu on an artefact's page.
definition-more = More
# The card of the one move an artefact waits for, when its state does not read.
next-step-title = Next step
# The next step of a development version.
next-release-candidate = Next step: load it as a release candidate
# What loading a release candidate needs.
next-release-candidate-line = It needs a version label of the form 1.2.0-rc.1, and its content passes the load checks again.
# The next step of a release candidate.
next-publish = Next step: a trusted signer publishes it
# What publishing needs.
next-publish-line = It needs a signer outside FerroTASK to run ferrotask artefact sign over this digest, and the signed version they write loaded here.
# The next step of a published version not yet approved.
next-approve = Next step: approve it
# What an approval needs.
next-approve-line = It needs a clinical approver who is no author, uploader or deployer to confirm the action class of every output and operation.
# The state of a published and approved version.
next-deploy = Ready to deploy
# What a published and approved version waits for.
next-deploy-line = It is published and approved. A deployment in Operations puts it to use.
# The state of a retired version.
next-retired = Retired
# The state of a deprecated or rejected version.
next-ended = No next step
# The summary of the other move of a release candidate.
next-other-move = Other move: back to development
# The link from the next step to the Approvals tab.
open-approvals = Open approvals
# The question before a version is rejected.
reject-question = Reject this version?
# What rejecting a version does.
reject-message = It moves to rejected and stays readable. No move is made from rejected, so a new version starts again from development.
# The question before a version is deprecated.
deprecate-question = Deprecate this version?
# What deprecating a version does.
deprecate-message = It moves to deprecated and stays readable. No move is made from deprecated.
# A lifecycle state that does not read.
state-unread = Not read
# The section of the other loaded versions of an artefact.
other-versions = Other versions
# An artefact with no other loaded version.
no-other-version = No other version of this artefact is loaded.
# The section of the dated records of a version.
version-records = Records of this version
# The record of a version's upload.
event-uploaded = Uploaded
# The table of approval records.
approval-records = Approvals and grants
# No approval record.
no-records = The artefact has no approval or grant.
# The column of a record's type.
column-record = Record
# The column of an approver.
column-approver = Approver
# The column of a role.
column-role = Role
# The column of what a record covers.
column-covers = Covers
# An approval or retirement record.
record-approval = Approval
# An automation grant.
record-grant = Automation grant
# The withdrawal of a grant.
record-withdrawal = Grant withdrawal
# The load report.
load-report = Load report
# A load report that refuses the artefact.
load-refused = The automation policy refuses these elements of the artefact.
# The column of a JSON pointer.
column-path = Path
# The column of an output or an operation.
column-element = Output or operation
# The column of an action class.
column-action-class = Action class
# The column of a handling.
column-handling = Handling
# No output or dispatch.
no-handled = The artefact has no output or dispatch.
# The actions a grant may cover.
grantable-actions = Actions a grant may cover
# Attended handling.
handling-attended = Attended
# Manual handling.
handling-manual = Manual
# Logistics handling.
handling-logistics = Logistics
# Proposal handling.
handling-proposal = Proposal
# Grantable handling.
handling-grantable = Grantable

# The deployments page.
deployments = Deployments
# The line under the deployments page's title.
deployments-lead = Every deployment at its latest version, with the automation ceiling in force.
# The accessible name of the deployments pager.
deployments-pager = Deployments pages
# The rows of the deployments listing.
noun-deployments = { $count ->
    [one] deployment
   *[other] deployments
}
    .empty = No deployments
    .opening = Deployments
# No deployment.
no-deployments = No deployment is on this page.
# The column of a deployment id.
column-deployment = Deployment
# The column of an automation ceiling.
column-ceiling = Automation ceiling
# The column of a data category.
column-data-category = Data category
# The column of who deployed.
column-deployed-by = Deployed by
# The card of the automation policy.
automation-policy = Automation policy
# The deployment switch.
unattended-clinical = Unattended clinical actions under a grant
# A switch that is on.
switch-on = On
# A switch that is off.
switch-off = Off
# The link to a setting's page.
show-setting = Show the setting
# A policy the operator's token may not read.
policy-forbidden = Your token does not carry the scope that reads the automation setting.
# The line beside a switch that is on.
switch-off-help = Turning it off takes effect at once.
# The term of what a change of the deployment switch does.
switch-change = A change
# The action that turns the deployment switch off.
switch-turn-off = Turn off
# The line beside a switch that is off.
switch-on-help = Turning it on takes effect once a clinical approver approves it.
# The action that opens the confirmation of turning the switch on.
switch-turn-on = Turn on
# The title of the confirmation of turning the switch on.
switch-on-title = Propose turning on unattended clinical actions?
# The sentence of the confirmation of turning the switch on.
switch-on-message = Once a clinical approver approves, actions a grant covers run with no person deciding them. FerroTASK first checks that the CDR declares what they need.
# The confirm that proposes turning the switch on.
switch-propose = Propose
# The notice of a refused switch.
switch-refused = The switch was not changed. The server refused the value for the reasons below.

# The name of the operations sub-navigation.
operations-navigation = Operations

# The queues page.
queues = Queues
# The line under the queues page's title.
queues-lead = The work queues and the scheduler, measured at { $value }.
# The card of the commit points.
commit-points = Commit points
# Commit points in intent.
commit-intent = Not yet committed
# Commit points in commit pending.
commit-pending = Commit pending
# Held commit points.
commit-held = Held by a halt
# The next commit attempt.
next-attempt = Next attempt
# The link to the halts that hold points.
show-halts = Show the halts
# The table of the commit points in commit pending or held.
waiting-commits = Waiting commit points
# No waiting commit point on the page.
no-waiting-commits = No commit point waits on this page.
# The accessible name of the waiting commit points pager.
waiting-commits-pager = Waiting commit points pages
# The rows of the waiting commit points listing.
noun-waiting-commits = { $count ->
    [one] waiting commit point
   *[other] waiting commit points
}
    .empty = No waiting commit points
    .opening = Waiting commit points
# The column of a template id.
column-template = Template
# The column of an attempt count.
column-attempts = Attempts
# The column of the selection of held points.
column-select = Select
# The accessible name of a held point's checkbox.
select-point = Select the commit point { $value }
# The column of a row's action.
column-act = Action
# The retry now submit of a commit pending point.
retry-now = Retry now
# The help line of the held points' reason.
held-decision-help = Each selected point records its own decision with this reason. A point is decided only once its halt is lifted.
# The submit that releases the selected held points.
release-selected = Release selected
# The submit that discards the selected held points.
discard-selected = Discard selected
# The notice of a refused post on the queues page.
queue-refused = The change was not made. Look at the item below.
# A decision form with no point selected.
selection-required = Select at least one held commit point.
# The head of a point the server would not decide or retry.
point-refused = Point not changed
# Why a point was not decided or retried.
point-not-in-state = This point is no longer in that state, or a halt still holds its artefact. { $count ->
    [0] No point was decided.
    [one] One point before it was decided.
   *[other] { $count } points before it were decided.
}
# The card of the dispatch lane.
dispatch-lane = Dispatch lane
# Dispatches due.
dispatch-due = Due
# Dispatches held.
dispatch-held = Held
# Dispatches open.
dispatch-open = Open
# Cancellations owed.
cancellations-owed = Cancellations owed
# The card of the outbound work.
outbound = Deliveries and journal
# Failing deliveries.
deliveries-failing = Deliveries failing
# Unpublished journal entries.
journal-unpublished = Journal entries not yet published
# The card of the scheduler.
scheduler = Scheduler
# Armed timers.
timers-armed = Timers armed
# Overdue timers.
timers-overdue = Timers overdue
# The oldest overdue timer.
oldest-overdue = Oldest overdue
# Timers firing.
timers-firing = Timers firing

# The rates page.
rates = Rates
# The line under the rates page's title.
rates-lead = The cards each decision module issued and how many were accepted or overridden. A rate near 100 % asks for review.
# No rate.
no-rates = No decision module has issued a card.
# The column of cards.
column-cards = Cards
# The column of accepted cards.
column-accepted = Accepted
# The column of overridden cards.
column-overridden = Overridden
# A count with its rate.
rate-of = { $count } ({ $value } %)
# The card that charts the rates of each decision module.
rates-chart = Rates per decision module
# The figure beside an acceptance rate's bar.
rate-accepted-bar = Accepted: { $count } of { $value } cards
# The figure beside an override rate's bar.
rate-overridden-bar = Overridden: { $count } of { $value } cards

# The audit page.
audit = Audit
# The line under the audit page's title.
audit-lead = The operator actions the signed journal records, newest first.
# The accessible name of the audit pager.
audit-pager = Audit pages
# The rows of the audit listing.
noun-actions = { $count ->
    [one] action
   *[other] actions
}
    .empty = No actions
    .opening = Actions
# No action.
no-actions = No operator action is on this page.
# The column of an entry type.
column-entry-type = Type
# The column of a signing role.
column-signing-role = Signed as
# The column of an actor.
column-actor = Actor
# The column of a step.
column-step = Step
# The column of what an action touched.
column-touched = Touched
# An artefact an action touched.
touched-artefact = artefact { $value }
# A deployment an action touched.
touched-deployment = deployment { $value }
# A settings group an action touched.
touched-group = settings group { $value }
# A halt an action touched.
touched-halt = halt { $value }

# The panel of a work plan's graph.
plan-graph = Plan graph
# The accessible name of a work plan's graph.
plan-graph-label = The work plan { $value }
# The accessible name of a work plan's graph, plan by plan.
plan-graph-list-label = The work plan { $value }, plan by plan
# A graph whose work plan the server did not give.
plan-graph-refused = The plan graph cannot be drawn: the work plan could not be read with your access.
# A graph whose definition is no work plan the draft's model reads.
plan-graph-unreadable = The plan graph cannot be drawn: the definition is not a work plan the Task Planning model reads.
# The closing paragraph of the dialog that explains the plan graph.
plan-graph-note = A task opens the definition it carries out, and a plan's name leads to its place in the list.
# A graph whose work plan's load report the server did not give.
plan-graph-report-refused = The plan graph cannot be drawn: the work plan's load report could not be read with your access.
# A graph whose definition holds an enumeration value the draft does not define.
plan-graph-unknown-value = The plan graph cannot be drawn: the definition holds a value the Task Planning draft does not define.
# A graph whose execution holds a state or a time the draft does not define.
plan-graph-unknown-state = The plan graph cannot be drawn: the execution holds a state or a time the Task Planning draft does not define.
# A branch taken when no other branch's guard holds.
branch-otherwise = Otherwise
# Two conditions that must both hold.
list-and = { $value } and { $item }
# Two states either of which counts.
list-or = { $value } or { $item }
# The condition a start waits for or an exit takes, as written.
start-when = when { $value }
# A start a person may override.
start-early = may start early
# A start a person confirms.
confirm-start = start
# An exit a person confirms.
confirm-exit = exit
# A choice a person confirms.
confirm-choice = choice
# The end of a repeat a person confirms.
confirm-repeat = end of repeat
# A dispatch a person confirms.
confirm-dispatch = dispatch
# A priority a person confirms.
confirm-priority = priority
# A priority a person confirms unless the implementation authorises it.
confirm-priority-unless-authorised = priority, unless authorised
# A due time counted from when the item is reached.
due-after = { $value } after it is reached
# The bound of a dispatch task's callback.
timeout-callback = callback, { $value }
# An exit that ends the item cancelled.
outcome-cancelled = cancelled
# An exit that ends the item completed.
outcome-completed = completed
# An exit that ends the item abandoned.
outcome-abandoned = abandoned
# An exit's outcome with the hold on started work.
outcome-held = { $value }, held { $hold }
# A timeout that abandons the item.
outcome-abandon = abandon
# A timeout that fails the item.
outcome-fail = fail
# A timeout that notifies.
outcome-notify = notify
# A timeout that notifies a performer.
outcome-notify-whom = notify { $value }
# Instances of a repeat.
repeat-instances = { $value } instances
# The instances a repeat waits for.
repeat-join = join { $count } of { $value }
# A repeat with a period between iterations.
repeat-every = every { $value }
# A repeat on a calendar schedule.
repeat-on = on { $value }
# The most iterations of a repeat.
repeat-times = { $value } times
# The fewest iterations of a repeat.
repeat-at-least = at least { $value } times
# A repeat that ends when its condition holds or its event occurs.
repeat-until = until { $value }
# A repeat bounded only by its scope.
repeat-again = again until its scope ends
# A span after the item is reached.
event-duration = after { $value }
# A state trigger whose condition counts when already true.
event-already-true = when { $value }, already true counts
# A notification from a performer.
event-notification-from = { $value } from { $from }
# Another item entering one of its states.
event-item = when { $item } is { $value }
# An offset from the timeline origin.
event-timeline = { $value } from the timeline origin
# An offset from the timeline origin at a time of day.
event-timeline-at = { $value } from the timeline origin, at { $time }
# A point of an appointment.
event-appointment = the appointment's { $value }
# An offset from a point of an appointment.
event-appointment-offset = { $value } from the appointment's { $point }
# The start of an appointment.
point-start = start
# The end of an appointment.
point-end = end
# The window of a related timing.
timing-window = { $value } to { $most }
# The least offset of a related timing.
timing-at-least = at least { $value }
# The most offset of a related timing.
timing-at-most = at most { $value }
# A related timing with no window.
timing-any = any time
# A related timing before another item starts.
timing-before-start = { $value } before { $item } starts
# A related timing before another item ends.
timing-before-end = { $value } before { $item } ends
# A related timing with another item's start.
timing-with-start = { $value } around { $item }'s start
# A related timing with another item's end.
timing-with-end = { $value } around { $item }'s end
# A related timing after another item starts.
timing-after-start = { $value } after { $item } starts
# A related timing after another item ends.
timing-after-end = { $value } after { $item } ends
# The meaning of the state planned.
state-planned-meaning = not available yet: its start conditions do not hold
# The meaning of the state available.
state-available-meaning = offered to performers
# The meaning of the state underway.
state-underway-meaning = the work has started
# The meaning of the state suspended.
state-suspended-meaning = started work is paused
# The meaning of the state completed.
state-completed-meaning = the work was done
# The meaning of the state cancelled.
state-cancelled-meaning = the work was not needed
# The meaning of the state abandoned.
state-abandoned-meaning = the work could not be done or finished
# The meaning of the state failed.
state-failed-meaning = a system or performer failure stopped the work
# The meaning of the state entered in error.
state-entered-in-error-meaning = recorded in error; it counts as no outcome
# The meaning of not reached.
state-not-reached-meaning = no execution has reached it
# The outcome of a lifecycle move.
done-moved = The artefact moved to its new lifecycle state.
# The outcome of a version loaded.
done-loaded = The version is loaded.
# The outcome of an approval of an artefact.
done-recorded = The artefact is approved.
# The outcome of a grant recorded.
done-granted = The grant is recorded.
# The outcome of a grant withdrawn.
done-ungranted = The grant is withdrawn.
# The outcome of an artefact retired.
done-retired = The artefact is retired. It stays readable.
# The notice above a refused change on an artefact's page.
change-refused = FerroTASK refused the change. Each code names what it refused.
# The card of an artefact's lifecycle.
lifecycle-title = Lifecycle
# The accessible name of an artefact's lifecycle steps.
lifecycle-label = Where this version stands in its lifecycle
# The lifecycle state development.
lifecycle-development = Development
# The lifecycle state release candidate.
lifecycle-release-candidate = Release candidate
# The lifecycle state published.
lifecycle-published = Published
# The lifecycle state deprecated.
lifecycle-deprecated = Deprecated
# The lifecycle state rejected.
lifecycle-rejected = Rejected
# An artefact whose lifecycle state could not be read.
lifecycle-unread = The lifecycle state could not be read, so no move is offered.
# The label of an artefact's content digest.
digest = Digest
# The button that copies a release candidate's digest for its signer.
copy-digest = Copy the digest
# A lifecycle state with no move from it.
no-move = No lifecycle move is made from this state.
# A retired artefact, which offers no move.
retired-no-move = This version is retired. It stays readable, and it offers no lifecycle move, approval or grant.
# The submit that rejects a version.
reject-version = Reject this version
# The submit that deprecates a version.
deprecate-version = Deprecate this version
# The label of a new version's version label.
new-version-label = Version label of the new version
# The help under a new version's version label.
new-version-help = The new version is loaded under the identifier with this label; this version keeps its state.
# The submit that loads a version as a release candidate.
load-release-candidate = Load as release candidate
# The submit that loads a version back in development.
load-development = Load as development version
# The label of a signed published version.
published-version = Signed published version
# The chooser of a signed published version.
choose-published = Choose the signed JSON file
# The line on how a release candidate is published.
publication-lead = A trusted signer runs ferrotask artefact sign on this release candidate. Check the digest above, then load the published version they signed.
# The submit that loads a signed published version.
load-published = Load the published version
# A lifecycle move to a state no form offers.
move-unknown = This lifecycle move is not offered.
# A lifecycle move the server refused.
move-refused = The lifecycle move is refused.
# A new version with no usable version label.
version-label-required = Give the version label as one word, such as 1.0.0-rc.1.
# A definition whose identifier or lifecycle state does not read.
definition-unread = The definition's identifier or lifecycle state does not read.
# A new version the server refused to load.
version-refused = The new version is not loaded.
# A published version the server refused.
publication-refused = The published version is not loaded.
# The card of an approval.
approve-title = Approve this version
# The legend of the classes an approver confirms.
confirm-classes = Confirm the action class of each output and operation
# The label of a risk assessment reference.
risk-reference = Risk assessment reference
# An approval that leaves a class unconfirmed.
confirm-every-class = Confirm the class of every output and operation.
# An approval or grant with no risk reference.
risk-reference-required = Give the risk assessment reference.
# An approval the server refused.
approval-refused = The approval is refused.
# The card of a grant.
grant-title = Record an automation grant
# The legend of the outputs a grant covers.
grant-outputs = Score outputs the grant covers
# The label of the tasks a grant covers.
grant-tasks = Plan items whose priority the grant covers
# The help under the tasks a grant covers.
grant-tasks-help = The plan item ids, separated by commas.
# The empty choice of a list.
no-choice = Choose
# The label of the GDPR Art 22(2) ground.
art22-ground = GDPR Art 22(2) ground
# The label of the GDPR Art 9(2) ground.
art9-ground = GDPR Art 9(2) ground
# Art 22(2)(a).
art22-contract = (a) a contract
# Art 22(2)(b).
art22-law = (b) Union or Member State law
# Art 22(2)(c).
art22-explicit-consent = (c) explicit consent
# Art 9(2)(a).
art9-explicit-consent = (a) explicit consent
# Art 9(2)(g).
art9-substantial-public-interest = (g) substantial public interest
# The label of the suitable measures reference.
measures-reference = Suitable measures reference
# The label of the Art 35 assessment reference.
assessment-reference = Art 35 assessment reference
# The submit that records a grant.
record-grant-action = Record the grant
# A grant that covers nothing.
grant-covers-nothing = Name at least one output or plan item the grant covers.
# A ground no list offers.
ground-unknown = Choose a ground from the list.
# A grant the server refused.
grant-refused = The grant is refused.
# The table of grants in force.
grants-in-force = Grants in force
# No grant in force.
no-grant-in-force = No grant is in force.
# The column of a grant's withdrawal.
column-withdraw = Withdraw
# The submit that withdraws a grant.
withdraw-grant = Withdraw the grant
# A withdrawal naming no grant.
no-such-grant = Name the grant to withdraw.
# A withdrawal the server refused.
withdrawal-refused = The withdrawal is refused.
# The title of the form for a new work plan.
authoring-title-work-plan = New work plan
# The title of the form for a new task definition.
authoring-title-task-definition = New task definition
# The title of the form for a new decision module.
authoring-title-decision-module = New decision module
# The title of the form for a new version of an artefact.
authoring-title-version = New version
# The line under an authoring form's title.
authoring-lead = Write the definition in the form. Check sends it to the dry run, which places each refusal on its field; Save checks it again and loads it.
# The submit that checks a definition by the dry run.
authoring-check = Check
# The submit that saves a definition.
authoring-save = Save
# The primary action that opens the form for a new work plan.
authoring-new-work-plan = New work plan
# The action that opens the form for a new task definition.
authoring-new-task-definition = New task definition
# The action that opens the form for a new decision module.
authoring-new-decision-module = New decision module
# The name of the menu of the other kinds of definition.
authoring-new-menu = Other kinds of definition
# The action that opens an artefact in a form as a new version.
authoring-edit-version = Edit as a new version
# A definition the dry run refuses nothing of.
authoring-clean = The dry run refuses nothing. Save loads this version.
# The notice above a definition the dry run refused.
authoring-refused = The definition is refused. Each refusal is drawn on the field it names, with its code.
# A refusal of a definition rule, beside its code.
authoring-finding-rule = Refused under the definition rule its code names.
# A refusal of a load check, beside its code.
authoring-finding-load-check = Refused under the load check its code names.
# A refusal of the load itself, beside its code.
authoring-finding-load = The load is refused under the code shown.
# A part of the form that does not read as the draft's model.
authoring-finding-unread = This part does not read as the draft's definition model.
# A number field that holds no whole number.
authoring-finding-number = Give a whole number.
# A choice that names no value of its list.
authoring-finding-choice = Choose a value from the list.
# An identifier whose version label names no state the console authors.
authoring-finding-label = Give a version label with alpha, beta or rc, such as 1.0.0-alpha.1: the console authors development and release candidate versions.
# A person whose sign-in carries no name to record as the author.
authoring-no-author = Your sign-in carries no name, so the console cannot record you as the author.
# A post of an authoring form that does not read.
authoring-post-unread = The form's post did not read, so the form starts again.
# A stored version that does not read as its draft, which no form opens.
authoring-unreadable = This version does not read as its draft, so the console cannot open it.
# The empty choice of a member that is not set.
authoring-not-set = Not set
# The choice yes.
authoring-yes = Yes
# The choice no.
authoring-no = No
# The kind task plan.
authoring-kind-task-plan = Task plan
# The kind task group.
authoring-kind-task-group = Task group
# The kind performable task.
authoring-kind-performable-task = Performable task
# The kind decision task.
authoring-kind-decision-task = Decision task
# The kind system request task.
authoring-kind-system-request-task = System request task
# The kind external request task.
authoring-kind-external-request-task = External request task
# The kind hand-off task.
authoring-kind-hand-off-task = Hand-off task
# The kind sub-plan task.
authoring-kind-sub-plan-task = Sub-plan task
# The kind decision call.
authoring-kind-decision-call = Decision call
# The kind parameter mapping.
authoring-kind-parameter-mapping = Parameter mapping
# The kind local variable.
authoring-kind-local-variable = Local variable
# The kind parameter variable.
authoring-kind-parameter-variable = Parameter variable
# The kind task definition.
authoring-kind-task-definition = Task definition
# The kind resource description.
authoring-kind-description = Description
# The kind description in one language.
authoring-kind-description-item = Description in one language
# The kind lifecycle record.
authoring-kind-lifecycle-record = Lifecycle record
# The kind data requirement.
authoring-kind-data-requirement = Data requirement
# The kind element binding.
authoring-kind-element-binding = Element binding
# The kind output definition.
authoring-kind-output-definition = Output
# The kind module terminology.
authoring-kind-terminology = Terminology
# The kind term set.
authoring-kind-term-set = Term set
# The kind term.
authoring-kind-term = Term
# The kind dependency manifest.
authoring-kind-dependencies = Dependencies
# The kind artefact pin.
authoring-kind-artefact-pin = Pinned artefact
# The label of an identifier within the definition.
authoring-field-id = Id
# The label of a name.
authoring-field-name = Name
# The label of an archetype node id.
authoring-field-archetype-node-id = Archetype node id
# The label of a definition's complete identifier.
authoring-field-definition-id = Identifier
# The help under a definition's complete identifier.
authoring-field-definition-id-help = The complete identifier with its version label, such as 1.0.0-alpha.1; the label decides the lifecycle state.
# The label of the original language.
authoring-field-original-language = Original language
# The help under a language.
authoring-field-language-help = An ISO 639-1 code, such as en.
# The label of a work plan's subject kind.
authoring-field-subject-kind = Subject
# The label of whether an item is required.
authoring-field-required = Required
# The label of a group's ordering.
authoring-field-ordering = Ordering
# The label of a group's join.
authoring-field-join = Join
# The label of a group's join count.
authoring-field-join-count = Join count
# The label of instructions to the performer.
authoring-field-instructions = Instructions
# The label of the task definition a task refines.
authoring-field-definition-ref = Task definition
# The label of an expected duration.
authoring-field-expected-duration = Expected duration
# The help under a duration.
authoring-field-duration-help = An ISO 8601 duration, such as PT30M.
# The label of the decision module a call names.
authoring-field-module = Decision module
# The label of a call's result variable.
authoring-field-result-variable = Result variable
# The label of a mapped parameter.
authoring-field-parameter = Parameter
# The label of a mapped variable.
authoring-field-variable = Variable
# The label of a type.
authoring-field-type = Type
# The label of a description.
authoring-field-description = Description
# The label of whether a variable holds the patient's data.
authoring-field-patient-derived = Derived from the patient's data
# The label of whether a parameter is mandatory.
authoring-field-is-mandatory = Mandatory
# The label of a task definition's task kind.
authoring-field-task-kind = Task kind
# The label of a language.
authoring-field-language = Language
# The label of a purpose.
authoring-field-purpose = Purpose
# The label of a use.
authoring-field-use = Use
# The label of a misuse.
authoring-field-misuse = Misuse
# The label of a definition's artefact family identifier.
authoring-field-uid = Family identifier
# The help under a definition's artefact family identifier.
authoring-field-uid-help = A UUID shared by every version with the same major version.
# The label of whether a definition is under change control.
authoring-field-is-controlled = Under change control
# The label of a description's title.
authoring-field-title = Title
# The label of a description's original namespace.
authoring-field-original-namespace = Original namespace
# The label of a description's original publisher.
authoring-field-original-publisher = Original publisher
# The label of a description's custodian namespace.
authoring-field-custodian-namespace = Custodian namespace
# The label of a description's custodian organisation.
authoring-field-custodian-organisation = Custodian organisation
# The label of a copyright statement.
authoring-field-copyright = Copyright
# The label of a licence statement.
authoring-field-licence = Licence
# The label of a resource package URI.
authoring-field-resource-package-uri = Resource package URI
# The label of keywords, one to a line.
authoring-field-keywords = Keywords, one to a line
# The label of a translation's accreditation.
authoring-field-accreditation = Accreditation
# The label of the version a translation was last made from.
authoring-field-version-last-translated = Version last translated
# The label of other contributors, one to a line.
authoring-field-other-contributors = Other contributors, one to a line
# The label of the key of an entry.
authoring-field-key = Key
# The kind translation.
authoring-kind-translation = Translation
# The kind annotations.
authoring-kind-annotations = Annotations
# The kind entry of a table of texts.
authoring-kind-entry = Entry
# The kind entry of a table of tables of texts.
authoring-kind-entry-table = Table
# The kind entry of a table of annotations by path.
authoring-kind-entry-language = Annotations in one language
# The section of a definition's annotations.
authoring-section-annotations = Annotations
# No annotations.
authoring-empty-annotations = No annotations yet.
# The section of a definition's translations.
authoring-section-translations = Translations
# No translations.
authoring-empty-translations = No translations yet.
# The section of intellectual property acknowledgements.
authoring-section-ip-acknowledgements = Intellectual property acknowledgements
# The section of references.
authoring-section-references = References
# The section of conversion details.
authoring-section-conversion-details = Conversion details
# The section of other details.
authoring-section-other-details = Other details
# The section of original resource URIs.
authoring-section-original-resource-uri = Original resource URIs
# The section of a translation's author.
authoring-section-author = Author
# The section of annotations by language.
authoring-section-documentation = Annotations by language
# The section of the entries an entry holds.
authoring-section-entries = Entries
# No entries.
authoring-empty-entries = No entries yet.
# No language code.
authoring-empty-language = No language code yet.
# Two entries of one table with the same key.
authoring-finding-duplicate-key = Give each entry of this table its own key.
# The label of a decision module's kind.
authoring-field-module-kind = Module kind
# The label of a decision module's language version.
authoring-field-language-version = Language version
# The label of an RM release.
authoring-field-rm-release = RM release
# The label of a decision module's population term.
authoring-field-population = Population term
# The label of a decision module's intended user terms.
authoring-field-intended-users = Intended user terms
# The help under a list of term codes.
authoring-field-codes-help = Term codes separated by spaces.
# The label of a decision module's automation ceiling.
authoring-field-automation-ceiling = Automation ceiling
# The label of whether a module is experimental.
authoring-field-experimental = Experimental
# The label of an archetype id.
authoring-field-archetype-id = Archetype id
# The label of a template id.
authoring-field-template-id = Template id
# The label of a data requirement's cardinality.
authoring-field-cardinality = Cardinality
# The label of a path.
authoring-field-path = Path
# The label of an RM type.
authoring-field-rm-type = RM type
# The label of an expression.
authoring-field-expression = Expression
# The label of an output's action class.
authoring-field-action-class = Action class
# The label of a term's code.
authoring-field-code = Code
# The label of a term's text.
authoring-field-text = Text
# The label of a pinned artefact's kind.
authoring-field-artefact-kind = Kind
# The section of a description.
authoring-section-description = Description
# A definition with no description.
authoring-empty-description = No description yet.
# The section of descriptions by language.
authoring-section-details = Descriptions by language
# No description in any language.
authoring-empty-details = No description in any language yet.
# The section of variables.
authoring-section-context = Variables
# No variables.
authoring-empty-context = No variables yet.
# The section of task plans.
authoring-section-plans = Task plans
# No task plans.
authoring-empty-plans = No task plans yet.
# The section of a plan's body.
authoring-section-body = Body
# A plan with no body.
authoring-empty-body = No body yet.
# The section of a group's members.
authoring-section-members = Members
# A group with no members.
authoring-empty-members = No members yet.
# The section of a task's decision call.
authoring-section-call = Decision call
# A task with no call.
authoring-empty-call = No call yet.
# The section of a call's inputs.
authoring-section-input-map = Inputs
# A call with no inputs.
authoring-empty-input-map = No inputs yet.
# The section of a call's mapped outputs.
authoring-section-output-map = Outputs into variables
# A call with no mapped outputs.
authoring-empty-output-map = No outputs mapped yet.
# The section of a module's lifecycle record.
authoring-section-lifecycle = Lifecycle record
# A module with no lifecycle record.
authoring-empty-lifecycle = No lifecycle record yet.
# The section of a module's data requirements.
authoring-section-data-requirements = Data requirements
# A module with no data requirements.
authoring-empty-data-requirements = No data requirements yet.
# The section of a requirement's elements.
authoring-section-elements = Elements
# A requirement with no elements.
authoring-empty-elements = No elements yet.
# The section of a module's outputs.
authoring-section-outputs = Outputs
# A module with no outputs.
authoring-empty-outputs = No outputs yet.
# The section of a module's terminology.
authoring-section-terminology = Terminology
# A module with no terminology.
authoring-empty-terminology = No terminology yet.
# The section of term sets by language.
authoring-section-term-sets = Term sets by language
# No term sets.
authoring-empty-term-sets = No term sets yet.
# The section of terms.
authoring-section-terms = Terms
# No terms.
authoring-empty-terms = No terms yet.
# The section of a module's dependencies.
authoring-section-dependencies = Dependencies
# A module with no dependencies.
authoring-empty-dependencies = No dependencies yet.
# The section of pinned artefacts.
authoring-section-artefacts = Pinned artefacts
# No pinned artefacts.
authoring-empty-artefacts = No pinned artefacts yet.
# A subject that is one individual.
authoring-subject-individual = One individual
# A subject that is a group.
authoring-subject-group = A group
# A sequential group.
authoring-ordering-sequential = Sequential
# A parallel group.
authoring-ordering-parallel = Parallel
# A join of every required member.
authoring-join-all = All
# A join of any one member.
authoring-join-any = Any
# A join of a count of members.
authoring-join-count = A count
# A calculator module.
authoring-module-calculator = Calculator
# A decision module kind.
authoring-module-decision = Decision
# A library module.
authoring-module-library = Library
# The ceiling proposal.
authoring-ceiling-proposal = Proposal
# The ceiling of unattended derived values.
authoring-ceiling-unattended-derived = Unattended derived values
# A cardinality of one.
authoring-cardinality-one = One
# A cardinality of many.
authoring-cardinality-many = Many
# The action class order.
authoring-class-order = Order
# The action class order cancel.
authoring-class-order-cancel = Order cancel
# The action class discharge or transfer.
authoring-class-discharge-transfer = Discharge or transfer
# The action class dose change.
authoring-class-dose-change = Dose change
# The action class score.
authoring-class-score = Score
# The action class observation note.
authoring-class-observation-note = Observation note
# The action class logistics.
authoring-class-logistics = Logistics
# The action class other clinical.
authoring-class-other-clinical = Other clinical
# A pinned archetype.
authoring-pin-archetype = Archetype
# A pinned operational template.
authoring-pin-operational-template = Operational template
# A pinned work plan.
authoring-pin-work-plan = Work plan
# A pinned module.
authoring-pin-module = Module
# The choice kind by condition.
authoring-choice-condition = By condition
# The choice kind by event.
authoring-choice-event = By event
# The choice kind by performer.
authoring-choice-performer = By performer
# The choice kind by value.
authoring-choice-value = By value
# The confirmation policy none.
authoring-confirmation-none = No confirmation
# The confirmation policy required.
authoring-confirmation-required = Confirmation required
# The trigger edge becomes true.
authoring-edge-becomes-true = When it becomes true
# The trigger edge is true.
authoring-edge-is-true = While it is true
# The empty line of a task's action.
authoring-empty-action = No action recorded.
# The empty line of a choice group's branches.
authoring-empty-branches = No branch yet.
# The empty line of one coded text.
authoring-empty-code = No code.
# The empty line of a list of coded texts.
authoring-empty-codes = No code yet.
# The empty line of a data set.
authoring-empty-data-set = No data set.
# The empty line of a group's discretionary items.
authoring-empty-discretionary-items = No discretionary item.
# The empty line of events.
authoring-empty-events = No event.
# The empty line of an exit specification.
authoring-empty-exit = No exit specification.
# The empty line of one expression.
authoring-empty-expression = No expression.
# The empty line of a list of expressions.
authoring-empty-expressions = No expression yet.
# The empty line of parameter mappings.
authoring-empty-mappings = No parameter mapped.
# The empty line of order keys.
authoring-empty-order = No order key.
# The empty line of an organisation reference.
authoring-empty-organisation = No organisation.
# The empty line of a performer specification.
authoring-empty-performer = No performer specification.
# The empty line of related timings.
authoring-empty-related = No related timing.
# The empty line of a repeat specification.
authoring-empty-repeat = No repeat specification.
# The empty line of a schedule.
authoring-empty-schedule = No schedule.
# The empty line of a start specification.
authoring-empty-start = No start specification.
# The empty line of a list of texts.
authoring-empty-texts = No entry yet.
# The empty line of a timeout specification.
authoring-empty-timeout = No timeout.
# The empty line of a time window.
authoring-empty-window = No time window.
# The exit outcome abandoned.
authoring-exit-abandoned = Abandoned
# The exit outcome cancelled.
authoring-exit-cancelled = Cancelled
# The exit outcome completed.
authoring-exit-completed = Completed
# The label of a timeout's delay.
authoring-field-after = After
# The label of a time window's anchor path.
authoring-field-anchor-path = Anchor path
# The label of whether a task waits for its callback.
authoring-field-blocking = Blocking
# The label of a choice group's kind.
authoring-field-choice-kind = Choice kind
# The label of a confirmation policy.
authoring-field-confirmation = Confirmation
# The label of how recent data must be.
authoring-field-currency = Currency
# The label of whether an order is descending.
authoring-field-descending = Descending
# The label of a duration.
authoring-field-duration = Duration
# The label of a trigger's edge.
authoring-field-edge = Edge
# The label of an element name.
authoring-field-element = Element
# The label of a window's end offset.
authoring-field-end-offset = End offset
# The label of a library definition's name.
authoring-field-expression-name = Library definition
# The label of a form id.
authoring-field-form-id = Form id
# The label of an exit's hold.
authoring-field-hold = Hold
# The label of whether each instance is the focus.
authoring-field-instance-is-focus = Instance is the focus
# The label of a repeat's instance variable.
authoring-field-instance-variable = Instance variable
# The label of whether an exit interrupts.
authoring-field-interrupting = Interrupting
# The label of whether a branch is the default.
authoring-field-is-default = Default branch
# The label of a plan item id.
authoring-field-item-id = Plan item id
# The label of a decision library.
authoring-field-library-ref = Decision library
# The help under a list of entries, one to a line.
authoring-field-lines-help = One entry to a line.
# The label of how often an item may be added.
authoring-field-max-additions = Most additions
# The label of a repeat's most count.
authoring-field-max-count = Most repeats
# The label of how old a read may be.
authoring-field-max-read-age = Most read age
# The label of a repeat's least count.
authoring-field-min-count = Fewest repeats
# The label of an offset.
authoring-field-offset = Offset
# The label of a timing's most offset.
authoring-field-offset-max = Most offset
# The label of a timing's least offset.
authoring-field-offset-min = Least offset
# The label of a service operation.
authoring-field-operation = Operation
# The label of an outcome.
authoring-field-outcome = Outcome
# The label of a call output.
authoring-field-output = Output
# The label of an override policy.
authoring-field-override = Override
# The label of whether repeats run in parallel.
authoring-field-parallel = Parallel
# The label of a repeat's period.
authoring-field-period = Period
# The label of the point of an appointment.
authoring-field-point = Point
# The label of a stored query's name.
authoring-field-query-name = Query name
# The label of a stored query's version.
authoring-field-query-version = Query version
# The label of a data requirement's reduction.
authoring-field-reduction = Reduction
# The label of a variable's refresh policy.
authoring-field-refresh = Refresh
# The label of a temporal relationship.
authoring-field-relationship = Relationship
# The label of a data requirement's selection.
authoring-field-selection = Selection
# The label of a service address.
authoring-field-service = Service
# The label of a window's start offset.
authoring-field-start-offset = Start offset
# The label of task states.
authoring-field-states = States
# The help under a list of task states.
authoring-field-states-help = Task states separated by spaces, such as completed cancelled.
# The label of a target definition.
authoring-field-target-definition = Target definition
# The label of a timing's target item.
authoring-field-target-id = Target item
# The label of a target task plan.
authoring-field-target-plan = Target task plan
# The label of a terminology.
authoring-field-terminology-id = Terminology
# The label of the version of a terminology a code is taken from.
authoring-field-terminology-version = Terminology version
# The help under a time of day.
authoring-field-time-help = An ISO 8601 time, such as 08:00:00.
# The label of a time of day.
authoring-field-time-of-day = Time of day
# The label of a value.
authoring-field-value = Value
# The kind appointment event.
authoring-kind-appointment-event = Appointment event
# The kind choice branch.
authoring-kind-choice-branch = Branch
# The kind choice group.
authoring-kind-choice-group = Choice group
# The kind clock event.
authoring-kind-clock-event = Clock event
# The kind data set specification.
authoring-kind-data-set-spec = Data set
# The kind discretionary item.
authoring-kind-discretionary-item = Discretionary item
# The kind duration event.
authoring-kind-duration-event = Duration event
# The kind entry action.
authoring-kind-entry-action = Entry action
# The kind exit specification.
authoring-kind-exit-spec = Exit specification
# The kind context expression.
authoring-kind-expression = Expression
# The kind external variable.
authoring-kind-external-variable = External variable
# The kind item event.
authoring-kind-item-event = Item event
# The kind notification event.
authoring-kind-notification-event = Notification event
# The kind order key.
authoring-kind-order-key = Order key
# The kind performer specification.
authoring-kind-performer-spec = Performer specification
# The kind query call.
authoring-kind-query-call = Query call
# The kind related timing.
authoring-kind-related-timing = Related timing
# The kind repeat specification.
authoring-kind-repeat-spec = Repeat specification
# The kind start specification.
authoring-kind-start-spec = Start specification
# The kind state trigger.
authoring-kind-state-trigger = State trigger
# The kind system call.
authoring-kind-system-call = System call
# The kind time window.
authoring-kind-time-window = Time window
# The kind timeline event.
authoring-kind-timeline-event = Timeline event
# The kind timeout specification.
authoring-kind-timeout-spec = Timeout
# The override policy allowed.
authoring-override-allowed = Allowed
# The override policy prohibited.
authoring-override-prohibited = Prohibited
# The override policy with a reason.
authoring-override-with-reason = Allowed with a reason
# The appointment point end.
authoring-point-end = End
# The appointment point start.
authoring-point-start = Start
# The reduction earliest.
authoring-reduction-earliest = Earliest
# The reduction first.
authoring-reduction-first = First
# The reduction latest.
authoring-reduction-latest = Latest
# The refresh policy on activation.
authoring-refresh-on-activation = On activation
# The refresh policy on change.
authoring-refresh-on-change = On change
# The refresh policy on use.
authoring-refresh-on-use = On use
# The temporal relationship after the end.
authoring-relation-after-end = After the end
# The temporal relationship after the start.
authoring-relation-after-start = After the start
# The temporal relationship before the end.
authoring-relation-before-end = Before the end
# The temporal relationship before the start.
authoring-relation-before-start = Before the start
# The temporal relationship with the end.
authoring-relation-with-end = With the end
# The temporal relationship with the start.
authoring-relation-with-start = With the start
# The section of a task's action.
authoring-section-action = Action
# The section of an action's activity.
authoring-section-activity = Activity
# The section of an item's applicability.
authoring-section-applicability = Applicability
# The section of an event's appointment.
authoring-section-appointment = Appointment
# The section of archetype details.
authoring-section-archetype-details = Archetype details
# The section of the event a timeout falls at.
authoring-section-at = At
# The section of authorised roles.
authoring-section-authorised-roles = Authorised roles
# The section of a choice group's branches.
authoring-section-branches = Branches
# The section of a callback timeout.
authoring-section-callback-timeout = Callback timeout
# The section of a task's capture data set.
authoring-section-capture = Capture
# The section of a condition.
authoring-section-condition = Condition
# The section of a parameter's default.
authoring-section-default = Default
# The section of a group's discretionary items.
authoring-section-discretionary-items = Discretionary items
# The section of a task's display data set.
authoring-section-display = Display
# The section of a branch's event.
authoring-section-event = Event
# The section of events.
authoring-section-events = Events
# The section of an exit specification.
authoring-section-exit = Exit
# The section of a mapping's expression.
authoring-section-expression = Expression
# The section of a task's focus.
authoring-section-focus = Focus
# The section of who a notification comes from.
authoring-section-from = From
# The section of a performer's function.
authoring-section-function = Function
# The section of guideline references.
authoring-section-guideline-references = Guideline references
# The section of indications.
authoring-section-indications = Indications
# The section of a variable's initial value.
authoring-section-initial = Initial value
# The section of a repeat's instances.
authoring-section-instances = Instances
# The section of an action's ISM transition.
authoring-section-ism-transition = ISM transition
# The section of a discretionary item's plan item.
authoring-section-item = Item
# The section of a performer's location.
authoring-section-location = Location
# The section of a notification's kind.
authoring-section-notification-kind = Notification kind
# The section of whom a timeout notifies.
authoring-section-notify = Notify
# The section of order keys.
authoring-section-order = Order
# The section of a request's order.
authoring-section-order-expression = Order
# The section of an organisation.
authoring-section-organisation = Organisation
# The section of a performer's party.
authoring-section-party = Party
# The section of a performer.
authoring-section-performer = Performer
# The section of a variable's populating call.
authoring-section-populating-call = Populating call
# The section of preconditions.
authoring-section-preconditions = Preconditions
# The section of a priority.
authoring-section-priority = Priority
# The section of a request's recipient.
authoring-section-recipient = Recipient
# The section of related timings.
authoring-section-related = Related timings
# The section of a repeat specification.
authoring-section-repeat = Repeat
# The section of a request kind.
authoring-section-request-kind = Request kind
# The section of roles.
authoring-section-roles = Roles
# The section of a schedule.
authoring-section-schedule = Schedule
# The section of a choice group's selector.
authoring-section-selector = Selector
# The section of a start specification.
authoring-section-start = Start
# The section of a work plan's timeline origin.
authoring-section-timeline-origin = Timeline origin
# The section of a timeout.
authoring-section-timeout = Timeout
# The section of whom a hand-off goes to.
authoring-section-to = To
# The section of the event a repeat runs until.
authoring-section-until = Until
# The section of the condition a repeat runs until.
authoring-section-until-condition = Until condition
# The section of a branch's value constraint.
authoring-section-value-constraint = Value constraint
# The section of a time window.
authoring-section-window = Time window
# The timeout outcome abandon.
authoring-timeout-abandon = Abandon
# The timeout outcome fail.
authoring-timeout-fail = Fail
# The timeout outcome notify.
authoring-timeout-notify = Notify
# The action kind draft entry.
authoring-action-draft-entry = Draft entry
# The action kind plan activation.
authoring-action-plan-activation = Plan activation
# The aggregation count.
authoring-aggregation-count = Count
# The aggregation maximum.
authoring-aggregation-max = Maximum
# The aggregation minimum.
authoring-aggregation-min = Minimum
# The aggregation sum.
authoring-aggregation-sum = Sum
# The fixture answer failure.
authoring-answer-failure = Failure
# The fixture answer false.
authoring-answer-false = False
# The fixture answer true.
authoring-answer-true = True
# The empty line of a list.
authoring-empty-list = Nothing added yet.
# The empty line of a member that is not set.
authoring-empty-member = Not set.
# The RM entry class ACTION.
authoring-entry-action = Action
# The RM entry class of an administrative entry.
authoring-entry-admin-entry = Admin entry
# The RM entry class EVALUATION.
authoring-entry-evaluation = Evaluation
# The RM entry class INSTRUCTION.
authoring-entry-instruction = Instruction
# The RM entry class OBSERVATION.
authoring-entry-observation = Observation
# The label of an action's kind.
authoring-field-action-kind = Action kind
# The label of the actions a suggestion takes.
authoring-field-actions = Actions
# The label of a table's aggregation.
authoring-field-aggregation = Aggregation
# The label of a digest's algorithm.
authoring-field-algorithm = Algorithm
# The label of an import's alias.
authoring-field-alias = Alias
# The label of a table input's allowed values.
authoring-field-allowed-values = Allowed values
# The label of a fixture's answer.
authoring-field-answer = Answer
# The label of a module's applicability conditions.
authoring-field-applicability = Applicability
# The label of the outputs a case authorises.
authoring-field-authorised-outputs = Authorised outputs
# The label of a function's body.
authoring-field-body = Body
# The label of an evidence citation.
authoring-field-citation = Citation
# The label of whether a case is for clinical use.
authoring-field-clinical-use = Clinical use
# The label of a fixture's first code.
authoring-field-code-a = First code
# The label of a fixture's second code.
authoring-field-code-b = Second code
# The label of whether a table is complete.
authoring-field-complete = Complete
# The label of a rule's condition.
authoring-field-condition = Condition
# The label of a parameter's constraint.
authoring-field-constraint = Constraint
# The label of the data requirement an input reads.
authoring-field-data-requirement = Data requirement
# The help under a date.
authoring-field-date-help = An ISO 8601 date, such as 2027-01-31.
# The help under a date and time.
authoring-field-date-time-help = An ISO 8601 date and time, such as 2027-01-31T10:00:00+01:00.
# The label of a parameter's default value.
authoring-field-default-value = Default value
# The label of a case's deployment ceiling.
authoring-field-deployment-ceiling = Deployment ceiling
# The label of a card's detail term.
authoring-field-detail = Detail term
# The label of a code's display text.
authoring-field-display = Display
# The label of the first effective date.
authoring-field-effective-from = Effective from
# The label of the last effective date.
authoring-field-effective-to = Effective to
# The label of what a rule emits.
authoring-field-emits = Emits
# The label of a module's endorsers.
authoring-field-endorsers = Endorsers
# The label of evidence references by name.
authoring-field-evidence = Evidence
# The label of a case's expected actions.
authoring-field-expected-actions = Expected actions
# The label of a case's expected cards.
authoring-field-expected-cards = Expected cards
# The label of a case's expected refusal.
authoring-field-expected-refusal = Expected refusal
# The label of a case's expected status.
authoring-field-expected-status = Expected status
# The label of a case's expected unattended acts.
authoring-field-expected-unattended = Expected unattended acts
# The label of a terminology function.
authoring-field-function = Function
# The label of a table's hit policy.
authoring-field-hit-policy = Hit policy
# The label of a card's indicator.
authoring-field-indicator = Indicator
# The label of a row's input entries.
authoring-field-input-entries = Input entries
# The label of a case's instant.
authoring-field-instant = Instant
# The label of a label term.
authoring-field-label = Label term
# The label of the last review date.
authoring-field-last-review-date = Last reviewed
# The label of a link's kind.
authoring-field-link-kind = Link kind
# The label of a most count.
authoring-field-max = Most
# The label of a least count.
authoring-field-min = Fewest
# The help under a list of names.
authoring-field-names-help = Names separated by spaces.
# The label of the next review date.
authoring-field-next-review-date = Next review
# The label of a code system's openEHR ids.
authoring-field-openehr-ids = openEHR terminology ids
# The label of a row's output entries.
authoring-field-output-entries = Output entries
# The label of a card's override reason terms.
authoring-field-override-reasons = Override reason terms
# The label of the work plan an action activates.
authoring-field-plan-id = Work plan
# The label of a rule set's policy.
authoring-field-policy = Policy
# The label of an output's precision.
authoring-field-precision = Precision
# The label of a table output's priority values.
authoring-field-priority-values = Priority values
# The label of whether an importing module may read a member.
authoring-field-public = Public
# The label of evidence quality.
authoring-field-quality = Quality
# The label of reasons.
authoring-field-reasons = Reasons
# The label of whether a suggestion is recommended.
authoring-field-recommended = Recommended
# The label of a function's result type.
authoring-field-result-type = Result type
# The label of a module's reviewers.
authoring-field-reviewers = Reviewers
# The label of an RM entry class.
authoring-field-rm-class = RM entry class
# The label of table rows by name.
authoring-field-rows = Rows
# The label of a rule by name.
authoring-field-rule = Rule
# The label of a rule's priority.
authoring-field-rule-priority = Priority
# The label of a rule set by name.
authoring-field-rule-set = Rule set
# The label of a card's selection behavior.
authoring-field-selection-behavior = Selection
# The label of a card's source term.
authoring-field-source-label = Source term
# The label of a card's source address.
authoring-field-source-url = Source address
# The label of a value's state.
authoring-field-state = State
# The label of a recommendation's strength.
authoring-field-strength = Strength
# The label of a card's summary term.
authoring-field-summary = Summary term
# The label of a code system.
authoring-field-system = System
# The label of a table by name.
authoring-field-table = Table
# The label of a binding's target.
authoring-field-target = Target
# The label of an output's target path.
authoring-field-target-path = Target path
# The label of an output's target template.
authoring-field-target-template-id = Target template
# The label of a time zone.
authoring-field-time-zone = Time zone
# The label of a time zone database version.
authoring-field-tzdb-version = Time zone database version
# The label of rows whose match is unknown.
authoring-field-unknown-rows = Unknown rows
# The label of an address.
authoring-field-uri = Address
# The label of a value set by name.
authoring-field-value-set = Value set
# The label of a version.
authoring-field-version = Version
# A number that does not read.
authoring-finding-real = Give a number.
# The terminology function equivalent.
authoring-function-equivalent = Equivalent
# The terminology function in value set.
authoring-function-in-value-set = In value set
# The terminology function subsumed by.
authoring-function-subsumed-by = Subsumed by
# The terminology function subsumes.
authoring-function-subsumes = Subsumes
# The hit policy any.
authoring-hit-any = Any
# The hit policy collect.
authoring-hit-collect = Collect
# The hit policy first.
authoring-hit-first = First
# The hit policy priority.
authoring-hit-priority = Priority
# The hit policy unique.
authoring-hit-unique = Unique
# The card indicator critical.
authoring-indicator-critical = Critical
# The card indicator info.
authoring-indicator-info = Information
# The card indicator warning.
authoring-indicator-warning = Warning
# The kind action definition.
authoring-kind-action-definition = Action
# The value kind Boolean.
authoring-kind-boolean = Yes or no
# The kind card definition.
authoring-kind-card-definition = Card
# The kind card link.
authoring-kind-card-link = Card link
# The kind code reference.
authoring-kind-code-ref = Code reference
# The kind code system reference.
authoring-kind-code-system-ref = Code system
# The kind content digest.
authoring-kind-content-digest = Digest
# The value kind date.
authoring-kind-date = Date
# The value kind date and time.
authoring-kind-date-time = Date and time
# The kind decision table.
authoring-kind-decision-table = Decision table
# The kind named definition.
authoring-kind-definition = Definition
# The value kind duration.
authoring-kind-duration = Duration
# The kind evidence reference.
authoring-kind-evidence-reference = Evidence reference
# The kind function definition.
authoring-kind-function-definition = Function
# The kind function parameter.
authoring-kind-function-parameter = Function parameter
# The kind input definition.
authoring-kind-input-definition = Input
# The value kind integer.
authoring-kind-integer = Whole number
# The kind module import.
authoring-kind-module-import = Import
# The kind named value.
authoring-kind-named-value = Named value
# The kind expected output value.
authoring-kind-output-value = Expected output
# The kind parameter definition.
authoring-kind-parameter-definition = Parameter
# The value kind real number.
authoring-kind-real = Number
# The kind rule.
authoring-kind-rule = Rule
# The kind expected rule outcome.
authoring-kind-rule-outcome = Expected rule outcome
# The kind rule set.
authoring-kind-rule-set = Rule set
# The value kind string.
authoring-kind-string = Text value
# The kind suggestion.
authoring-kind-suggestion-definition = Suggestion
# The kind table input.
authoring-kind-table-input = Table input
# The kind expected table outcome.
authoring-kind-table-outcome = Expected table outcome
# The kind table output.
authoring-kind-table-output = Table output
# The kind table row.
authoring-kind-table-row = Table row
# The value kind terminology code.
authoring-kind-terminology-code = Terminology code
# The kind RM data value, a value of type Any that is an RM object.
authoring-kind-data-value = RM data value
# The kind terminology fixture.
authoring-kind-terminology-fixture = Terminology answer
# The kind test case.
authoring-kind-test-case = Test case
# The value kind time.
authoring-kind-time = Time
# The kind value binding.
authoring-kind-value-binding = Value binding
# The kind value set reference.
authoring-kind-value-set-ref = Value set
# The link kind absolute.
authoring-link-absolute = Absolute
# The link kind SMART.
authoring-link-smart = SMART app
# The rule set policy all.
authoring-policy-all = All rules
# The rule set policy first.
authoring-policy-first = First rule that fires
# The evidence quality high.
authoring-quality-high = High
# The evidence quality low.
authoring-quality-low = Low
# The evidence quality moderate.
authoring-quality-moderate = Moderate
# The evidence quality very low.
authoring-quality-very-low = Very low
# The rule outcome fired.
authoring-rule-fired = Fired
# The rule outcome not fired.
authoring-rule-not-fired = Not fired
# The rule outcome not reached.
authoring-rule-not-reached = Not reached
# The rule outcome unknown.
authoring-rule-unknown = Unknown
# The section of a module's actions.
authoring-section-actions = Actions
# The section of a module's cards.
authoring-section-cards = Cards
# The section of code systems.
authoring-section-code-systems = Code systems
# The section of codes.
authoring-section-codes = Codes
# The section of decision tables.
authoring-section-decision-tables = Decision tables
# The section of named definitions.
authoring-section-definitions = Definitions
# The section of a pin's digest.
authoring-section-digest = Digest
# The section of evidence references.
authoring-section-evidence = Evidence
# The section of a case's expected outputs.
authoring-section-expected-outputs = Expected outputs
# The section of a case's expected rule outcomes.
authoring-section-expected-rule-outcomes = Expected rule outcomes
# The section of a case's expected table outcomes.
authoring-section-expected-table-outcomes = Expected table outcomes
# The section of functions.
authoring-section-functions = Functions
# The section of imports.
authoring-section-imports = Imports
# The section of an import's input bindings.
authoring-section-input-bindings = Input bindings
# The section of inputs.
authoring-section-inputs = Inputs
# The section of a card's links.
authoring-section-links = Links
# The section of parameters.
authoring-section-parameters = Parameters
# The section of a table's rows.
authoring-section-rows = Rows
# The section of rule sets.
authoring-section-rule-sets = Rule sets
# The section of a rule set's rules.
authoring-section-rules = Rules
# The section of a card's suggestions.
authoring-section-suggestions = Suggestions
# The section of a table's inputs.
authoring-section-table-inputs = Inputs
# The section of a table's outputs.
authoring-section-table-outputs = Outputs
# The section of a case's terminology answers.
authoring-section-terminology-fixtures = Terminology answers
# The section of a module's test cases.
authoring-section-test-cases = Test cases
# The section of a value.
authoring-section-value = Value
# The section of the partly filled entries an entry action starts from.
authoring-section-prototype = Prototype entries
# The section of the compositions a test case reads as the EHR.
authoring-section-compositions = Compositions
# The section of value sets.
authoring-section-value-sets = Value sets
# The section of an action's values.
authoring-section-values = Values
# The selection behavior any.
authoring-selection-any = Any number
# The selection behavior at most one.
authoring-selection-at-most-one = At most one
# The value state absent.
authoring-state-absent = Absent
# The value state present.
authoring-state-present = Present
# The value state unknown.
authoring-state-unknown = Unknown
# The evaluation status completed.
authoring-status-completed = Completed
# The evaluation status data required.
authoring-status-data-required = Data required
# The evaluation status failed.
authoring-status-failed = Failed
# The evaluation status not applicable.
authoring-status-not-applicable = Not applicable
# The recommendation strength strong.
authoring-strength-strong = Strong
# The recommendation strength weak.
authoring-strength-weak = Weak
# The card of a retirement.
retire-title = Retire this version
# The line above a retirement.
retire-lead = A retired version stays readable. No new instance or evaluation starts from it, every grant on it stops, and executions already running finish on it.
# The submit that retires a version.
retire-version = Retire the version
# A retirement the server refused.
retirement-refused = The retirement is refused.

# The RM class `ACCESS_GROUP_REF`.
authoring-rm-kind-access-group-ref = Access group ref
# The RM class `ACTION`.
authoring-rm-kind-action = Action
# The RM class `ACTIVITY`.
authoring-rm-kind-activity = Activity
# The RM class `ADMIN_ENTRY`.
authoring-rm-kind-admin-entry = Admin entry
# The RM class `ARCHETYPED`.
authoring-rm-kind-archetyped = Archetyped
# The RM class `ARCHETYPE_ID`.
authoring-rm-kind-archetype-id = Archetype ID
# The RM class `CARE_ENTRY`.
authoring-rm-kind-care-entry = Care entry
# The RM class `CLUSTER`.
authoring-rm-kind-cluster = Cluster
# The RM class `CODE_PHRASE`.
authoring-rm-kind-code-phrase = Code phrase
# The RM class `COMPOSITION`.
authoring-rm-kind-composition = Composition
# The RM class `CONTENT_ITEM`.
authoring-rm-kind-content-item = Content item
# The RM class `DATA_VALUE`.
authoring-rm-kind-data-value = Data value
# The RM class `DV_ABSOLUTE_QUANTITY`.
authoring-rm-kind-dv-absolute-quantity = Absolute quantity
# The RM class `DV_AMOUNT`.
authoring-rm-kind-dv-amount = Amount
# The RM class `DV_BOOLEAN`.
authoring-rm-kind-dv-boolean = Boolean
# The RM class `DV_CODED_TEXT`.
authoring-rm-kind-dv-coded-text = Coded text
# The RM class `DV_COUNT`.
authoring-rm-kind-dv-count = Count
# The RM class `DV_DATE`.
authoring-rm-kind-dv-date = Date
# The RM class `DV_DATE_TIME`.
authoring-rm-kind-dv-date-time = Date time
# The RM class `DV_DURATION`.
authoring-rm-kind-dv-duration = Duration
# The RM class `DV_EHR_URI`.
authoring-rm-kind-dv-ehr-uri = EHR URI
# The RM class `DV_ENCAPSULATED`.
authoring-rm-kind-dv-encapsulated = Encapsulated
# The RM class `DV_GENERAL_TIME_SPECIFICATION`.
authoring-rm-kind-dv-general-time-specification = General time specification
# The RM class `DV_IDENTIFIER`.
authoring-rm-kind-dv-identifier = Identifier
# The RM class `DV_INTERVAL`.
authoring-rm-kind-dv-interval = Interval
# The RM class `DV_MULTIMEDIA`.
authoring-rm-kind-dv-multimedia = Multimedia
# The RM class `DV_ORDERED`.
authoring-rm-kind-dv-ordered = Ordered
# The RM class `DV_ORDINAL`.
authoring-rm-kind-dv-ordinal = Ordinal
# The RM class `DV_PARAGRAPH`.
authoring-rm-kind-dv-paragraph = Paragraph
# The RM class `DV_PARSABLE`.
authoring-rm-kind-dv-parsable = Parsable
# The RM class `DV_PERIODIC_TIME_SPECIFICATION`.
authoring-rm-kind-dv-periodic-time-specification = Periodic time specification
# The RM class `DV_PROPORTION`.
authoring-rm-kind-dv-proportion = Proportion
# The RM class `DV_QUANTIFIED`.
authoring-rm-kind-dv-quantified = Quantified
# The RM class `DV_QUANTITY`.
authoring-rm-kind-dv-quantity = Quantity
# The RM class `DV_SCALE`.
authoring-rm-kind-dv-scale = Scale
# The RM class `DV_STATE`.
authoring-rm-kind-dv-state = State
# The RM class `DV_TEMPORAL`.
authoring-rm-kind-dv-temporal = Temporal
# The RM class `DV_TEXT`.
authoring-rm-kind-dv-text = Text
# The RM class `DV_TIME`.
authoring-rm-kind-dv-time = Time
# The RM class `DV_TIME_SPECIFICATION`.
authoring-rm-kind-dv-time-specification = Time specification
# The RM class `DV_URI`.
authoring-rm-kind-dv-uri = URI
# The RM class `ELEMENT`.
authoring-rm-kind-element = Element
# The RM class `ENTRY`.
authoring-rm-kind-entry = Entry
# The RM class `EVALUATION`.
authoring-rm-kind-evaluation = Evaluation
# The RM class `EVENT`.
authoring-rm-kind-event = Event
# The RM class `EVENT_CONTEXT`.
authoring-rm-kind-event-context = Event context
# The RM class `FEEDER_AUDIT`.
authoring-rm-kind-feeder-audit = Feeder audit
# The RM class `FEEDER_AUDIT_DETAILS`.
authoring-rm-kind-feeder-audit-details = Feeder audit details
# The RM class `GENERIC_ENTRY`.
authoring-rm-kind-generic-entry = Generic entry
# The RM class `GENERIC_ID`.
authoring-rm-kind-generic-id = Generic ID
# The RM class `HIER_OBJECT_ID`.
authoring-rm-kind-hier-object-id = Hier object ID
# The RM class `HISTORY`.
authoring-rm-kind-history = History
# The RM class `INSTRUCTION`.
authoring-rm-kind-instruction = Instruction
# The RM class `INSTRUCTION_DETAILS`.
authoring-rm-kind-instruction-details = Instruction details
# The RM class `INTERVAL_EVENT`.
authoring-rm-kind-interval-event = Interval event
# The RM class `ISM_TRANSITION`.
authoring-rm-kind-ism-transition = ISM transition
# The RM class `ITEM`.
authoring-rm-kind-item = Item
# The RM class `ITEM_LIST`.
authoring-rm-kind-item-list = Item list
# The RM class `ITEM_SINGLE`.
authoring-rm-kind-item-single = Item single
# The RM class `ITEM_STRUCTURE`.
authoring-rm-kind-item-structure = Item structure
# The RM class `ITEM_TABLE`.
authoring-rm-kind-item-table = Item table
# The RM class `ITEM_TREE`.
authoring-rm-kind-item-tree = Item tree
# The RM class `LINK`.
authoring-rm-kind-link = Link
# The RM class `LOCATABLE_REF`.
authoring-rm-kind-locatable-ref = Locatable ref
# The RM class `OBJECT_ID`.
authoring-rm-kind-object-id = Object ID
# The RM class `OBJECT_REF`.
authoring-rm-kind-object-ref = Object ref
# The RM class `OBJECT_VERSION_ID`.
authoring-rm-kind-object-version-id = Object version ID
# The RM class `OBSERVATION`.
authoring-rm-kind-observation = Observation
# The RM class `PARTICIPATION`.
authoring-rm-kind-participation = Participation
# The RM class `PARTY_IDENTIFIED`.
authoring-rm-kind-party-identified = Party identified
# The RM class `PARTY_PROXY`.
authoring-rm-kind-party-proxy = Party proxy
# The RM class `PARTY_REF`.
authoring-rm-kind-party-ref = Party ref
# The RM class `PARTY_RELATED`.
authoring-rm-kind-party-related = Party related
# The RM class `PARTY_SELF`.
authoring-rm-kind-party-self = Party self
# The RM class `POINT_EVENT`.
authoring-rm-kind-point-event = Point event
# The RM class `REFERENCE_RANGE`.
authoring-rm-kind-reference-range = Reference range
# The RM class `SECTION`.
authoring-rm-kind-section = Section
# The RM class `TEMPLATE_ID`.
authoring-rm-kind-template-id = Template ID
# The RM class `TERMINOLOGY_ID`.
authoring-rm-kind-terminology-id = Terminology ID
# The RM class `TERM_MAPPING`.
authoring-rm-kind-term-mapping = Term mapping
# The RM class `UID_BASED_ID`.
authoring-rm-kind-uid-based-id = UID based ID
# The RM attribute `accuracy`.
authoring-rm-member-accuracy = Accuracy
# The RM attribute `accuracy_is_percent`.
authoring-rm-member-accuracy-is-percent = Accuracy is percent
# The RM attribute `action_archetype_id`.
authoring-rm-member-action-archetype-id = Action archetype ID
# The RM attribute `activities`.
authoring-rm-member-activities = Activities
# The RM attribute `activity_id`.
authoring-rm-member-activity-id = Activity ID
# The RM attribute `alternate_text`.
authoring-rm-member-alternate-text = Alternate text
# The RM attribute `archetype_details`.
authoring-rm-member-archetype-details = Archetype details
# The RM attribute `archetype_id`.
authoring-rm-member-archetype-id = Archetype ID
# The RM attribute `archetype_node_id`.
authoring-rm-member-archetype-node-id = Archetype node ID
# The RM attribute `assigner`.
authoring-rm-member-assigner = Assigner
# The RM attribute `careflow_step`.
authoring-rm-member-careflow-step = Careflow step
# The RM attribute `category`.
authoring-rm-member-category = Category
# The RM attribute `charset`.
authoring-rm-member-charset = Charset
# The RM attribute `code_string`.
authoring-rm-member-code-string = Code string
# The RM attribute `composer`.
authoring-rm-member-composer = Composer
# The RM attribute `compression_algorithm`.
authoring-rm-member-compression-algorithm = Compression algorithm
# The RM attribute `content`.
authoring-rm-member-content = Content
# The RM attribute `context`.
authoring-rm-member-context = Context
# The RM attribute `current_state`.
authoring-rm-member-current-state = Current state
# The RM attribute `data`.
authoring-rm-member-data = Data
# The RM attribute `defining_code`.
authoring-rm-member-defining-code = Defining code
# The RM attribute `denominator`.
authoring-rm-member-denominator = Denominator
# The RM attribute `description`.
authoring-rm-member-description = Description
# The RM attribute `duration`.
authoring-rm-member-duration = Duration
# The RM attribute `encoding`.
authoring-rm-member-encoding = Encoding
# The RM attribute `end_time`.
authoring-rm-member-end-time = End time
# The RM attribute `events`.
authoring-rm-member-events = Events
# The RM attribute `expiry_time`.
authoring-rm-member-expiry-time = Expiry time
# The RM attribute `external_ref`.
authoring-rm-member-external-ref = External ref
# The RM attribute `feeder_audit`.
authoring-rm-member-feeder-audit = Feeder audit
# The RM attribute `feeder_system_audit`.
authoring-rm-member-feeder-system-audit = Feeder system audit
# The RM attribute `feeder_system_item_ids`.
authoring-rm-member-feeder-system-item-ids = Feeder system item ids
# The RM attribute `formalism`.
authoring-rm-member-formalism = Formalism
# The RM attribute `formatting`.
authoring-rm-member-formatting = Formatting
# The RM attribute `function`.
authoring-rm-member-function = Function
# The RM attribute `guideline_id`.
authoring-rm-member-guideline-id = Guideline ID
# The RM attribute `health_care_facility`.
authoring-rm-member-health-care-facility = Health care facility
# The RM attribute `hyperlink`.
authoring-rm-member-hyperlink = Hyperlink
# The RM attribute `id`.
authoring-rm-member-id = ID
# The RM attribute `identifiers`.
authoring-rm-member-identifiers = Identifiers
# The RM attribute `instruction_details`.
authoring-rm-member-instruction-details = Instruction details
# The RM attribute `instruction_id`.
authoring-rm-member-instruction-id = Instruction ID
# The RM attribute `integrity_check`.
authoring-rm-member-integrity-check = Integrity check
# The RM attribute `integrity_check_algorithm`.
authoring-rm-member-integrity-check-algorithm = Integrity check algorithm
# The RM attribute `is_terminal`.
authoring-rm-member-is-terminal = Is terminal
# The RM attribute `ism_transition`.
authoring-rm-member-ism-transition = ISM transition
# The RM attribute `issuer`.
authoring-rm-member-issuer = Issuer
# The RM attribute `item`.
authoring-rm-member-item = Item
# The RM attribute `items`.
authoring-rm-member-items = Items
# The RM attribute `language`.
authoring-rm-member-language = Language
# The RM attribute `links`.
authoring-rm-member-links = Links
# The RM attribute `location`.
authoring-rm-member-location = Location
# The RM attribute `lower`.
authoring-rm-member-lower = Lower
# The RM attribute `lower_included`.
authoring-rm-member-lower-included = Lower included
# The RM attribute `lower_unbounded`.
authoring-rm-member-lower-unbounded = Lower unbounded
# The RM attribute `magnitude`.
authoring-rm-member-magnitude = Magnitude
# The RM attribute `magnitude_status`.
authoring-rm-member-magnitude-status = Magnitude status
# The RM attribute `mappings`.
authoring-rm-member-mappings = Mappings
# The RM attribute `match`.
authoring-rm-member-match = Match
# The RM attribute `math_function`.
authoring-rm-member-math-function = Math function
# The RM attribute `meaning`.
authoring-rm-member-meaning = Meaning
# The RM attribute `media_type`.
authoring-rm-member-media-type = Media type
# The RM attribute `mode`.
authoring-rm-member-mode = Mode
# The RM attribute `name`.
authoring-rm-member-name = Name
# The RM attribute `namespace`.
authoring-rm-member-namespace = Namespace
# The RM attribute `narrative`.
authoring-rm-member-narrative = Narrative
# The RM attribute `normal_range`.
authoring-rm-member-normal-range = Normal range
# The RM attribute `normal_status`.
authoring-rm-member-normal-status = Normal status
# The RM attribute `null_flavour`.
authoring-rm-member-null-flavour = Null flavour
# The RM attribute `null_reason`.
authoring-rm-member-null-reason = Null reason
# The RM attribute `numerator`.
authoring-rm-member-numerator = Numerator
# The RM attribute `origin`.
authoring-rm-member-origin = Origin
# The RM attribute `original_content`.
authoring-rm-member-original-content = Original content
# The RM attribute `originating_system_audit`.
authoring-rm-member-originating-system-audit = Originating system audit
# The RM attribute `originating_system_item_ids`.
authoring-rm-member-originating-system-item-ids = Originating system item ids
# The RM attribute `other_context`.
authoring-rm-member-other-context = Other context
# The RM attribute `other_details`.
authoring-rm-member-other-details = Other details
# The RM attribute `other_participations`.
authoring-rm-member-other-participations = Other participations
# The RM attribute `other_reference_ranges`.
authoring-rm-member-other-reference-ranges = Other reference ranges
# The RM attribute `participations`.
authoring-rm-member-participations = Participations
# The RM attribute `path`.
authoring-rm-member-path = Path
# The RM attribute `performer`.
authoring-rm-member-performer = Performer
# The RM attribute `period`.
authoring-rm-member-period = Period
# The RM attribute `precision`.
authoring-rm-member-precision = Precision
# The RM attribute `preferred_term`.
authoring-rm-member-preferred-term = Preferred term
# The RM attribute `protocol`.
authoring-rm-member-protocol = Protocol
# The RM attribute `provider`.
authoring-rm-member-provider = Provider
# The RM attribute `purpose`.
authoring-rm-member-purpose = Purpose
# The RM attribute `range`.
authoring-rm-member-range = Range
# The RM attribute `reason`.
authoring-rm-member-reason = Reason
# The RM attribute `relationship`.
authoring-rm-member-relationship = Relationship
# The RM attribute `rm_version`.
authoring-rm-member-rm-version = Rm version
# The RM attribute `rows`.
authoring-rm-member-rows = Rows
# The RM attribute `sample_count`.
authoring-rm-member-sample-count = Sample count
# The RM attribute `scheme`.
authoring-rm-member-scheme = Scheme
# The RM attribute `setting`.
authoring-rm-member-setting = Setting
# The RM attribute `size`.
authoring-rm-member-size = Size
# The RM attribute `start_time`.
authoring-rm-member-start-time = Start time
# The RM attribute `state`.
authoring-rm-member-state = State
# The RM attribute `subject`.
authoring-rm-member-subject = Subject
# The RM attribute `summary`.
authoring-rm-member-summary = Summary
# The RM attribute `symbol`.
authoring-rm-member-symbol = Symbol
# The RM attribute `system_id`.
authoring-rm-member-system-id = System ID
# The RM attribute `target`.
authoring-rm-member-target = Target
# The RM attribute `template_id`.
authoring-rm-member-template-id = Template ID
# The RM attribute `terminology_id`.
authoring-rm-member-terminology-id = Terminology ID
# The RM attribute `territory`.
authoring-rm-member-territory = Territory
# The RM attribute `thumbnail`.
authoring-rm-member-thumbnail = Thumbnail
# The RM attribute `time`.
authoring-rm-member-time = Time
# The RM attribute `timing`.
authoring-rm-member-timing = Timing
# The RM attribute `transition`.
authoring-rm-member-transition = Transition
# The RM attribute `type`.
authoring-rm-member-type = Type
# The RM attribute `uid`.
authoring-rm-member-uid = UID
# The RM attribute `units`.
authoring-rm-member-units = Units
# The RM attribute `units_display_name`.
authoring-rm-member-units-display-name = Units display name
# The RM attribute `units_system`.
authoring-rm-member-units-system = Units system
# The RM attribute `upper`.
authoring-rm-member-upper = Upper
# The RM attribute `upper_included`.
authoring-rm-member-upper-included = Upper included
# The RM attribute `upper_unbounded`.
authoring-rm-member-upper-unbounded = Upper unbounded
# The RM attribute `uri`.
authoring-rm-member-uri = URI
# The RM attribute `value`.
authoring-rm-member-value = Value
# The RM attribute `version_id`.
authoring-rm-member-version-id = Version ID
# The RM attribute `wf_definition`.
authoring-rm-member-wf-definition = Wf definition
# The RM attribute `wf_details`.
authoring-rm-member-wf-details = Wf details
# The RM attribute `width`.
authoring-rm-member-width = Width
# The RM attribute `workflow_id`.
authoring-rm-member-workflow-id = Workflow ID
# The title of the page that compares two versions of an artefact.
compare-title = Compare versions
# The line under the comparison's title.
compare-lead = Every change from the version compared with to { $value }, by its place in the definition.
# The action that leads from the comparison back to the artefact.
compare-back = Back to the definition
# The link of the approval card to the comparison with the last published version.
compare-review = Review the changes
# The card of the version choice.
compare-versions = Versions
# The label of the version to compare with.
compare-with = Compare with
# The submit of the version choice.
compare-submit = Compare
# A version choice with no other version of the definition loaded.
compare-no-other = No other version of this definition is loaded.
# The earlier side of a comparison.
compare-before = Before
# The later side of a comparison.
compare-after = After
# The card and the table of the changes.
compare-changes = Changes
# A place only the later version holds.
compare-added = Added
# A place only the earlier version holds.
compare-removed = Removed
# A place whose value differs.
compare-changed = Changed
# Elements of a list that stand in another order.
compare-reordered = Reordered
# The place of a change to the whole definition.
compare-root = The whole definition
# An element of a list by its position.
compare-position = Item { $count }
# A comparison that found no change.
compare-same = No changes
# The line of a comparison that found no change.
compare-same-line = The two versions hold the same definition.
# A comparison with no version chosen and no published one before this.
compare-no-published = No published version to compare with
# The line of a comparison with no version to compare with.
compare-no-published-line = No published version of this definition precedes this one. Choose a version to compare with.
# A comparison of two identifiers that are not versions of one definition.
compare-unrelated = Only two versions of one definition compare: the version chosen is not a version of this definition.
# A comparison whose definitions do not read as JSON.
compare-unreadable = The two versions cannot be compared: a definition the server served does not read.
# The column of a change's place.
column-place = Place
# The column of a change's JSON pointer.
column-pointer = Pointer
# The column of what changed.
column-change = Change
