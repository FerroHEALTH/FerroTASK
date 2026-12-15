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
# The operator's name when the provider gave none.
operator-unnamed = Operator
# The line under the operator's name in the menu.
menu-line = Signed in to the FerroTASK Console
# Your preferences, the page's title.
preferences = Your preferences

# The instances page.
instances = Instances
# The line under the instances page's title.
instances-lead = The work plan executions FerroTASK runs, oldest first, by their own uid.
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
execution-lead = The execution's records: no subject, EHR, performer or value.
# The card of an execution's own record.
execution-record = Execution record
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
show-history = Show the history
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
# The column of the actor's kind and role.
column-source = Actor
# The event of a subject whose key an erasure destroyed.
event-erased = Erased

# The settings page.
settings = Settings
# The line under the settings page's title.
settings-lead = The runtime settings, each group with its version and whether it holds its default.
# The table of settings groups.
settings-groups = Settings groups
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
# The submit that sets the global halt.
halt-global = Halt everything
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
# The card and submit that halt an artefact.
halt-artefact = Halt an artefact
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
# The column of the release and discard forms.
column-decide = Decide
# The release submit.
release = Release
# The discard submit.
discard = Discard
# The notice of a refused halt form.
halt-refused = The change was not made. Correct the field below and try again.
# A form with no reason.
reason-required = Give a reason.
# A reason the audit details cannot carry.
reason-unrecordable = Give a reason on one line, in plain ASCII letters, with no double quote.
# A halt naming no known artefact.
no-such-artefact = No artefact has this declared id.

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
# The title of an unreachable server.
unreachable-title = FerroTASK did not answer
# The body of an unreachable server.
unreachable-body = The console could not reach FerroTASK, or its answer did not read.
# The way back to the instances.
back-to-instances = Back to the instances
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
