// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
  arrow,
  box,
  code,
  day,
  does,
  doors,
  drawing,
  facts,
  figures as list,
  heading,
  label,
  main,
  note,
  opening,
  say,
  section,
  stack,
  text,
} from '@ferrohealth/site';

const REPO = 'https://github.com/FerroHEALTH/FerroTASK';
const DOCS = `${REPO}/tree/main/docs`;
const file = (path) => `${REPO}/blob/main/${path}`;

const task = (who, what, when, own = false) => box(`${label(who)}${main(what)}<p>${when}</p>`, { own });
const plan = drawing(
  'ferrotask',
  'A care plan for a suspected infection. A nurse takes blood, done at 09:40. A doctor judges the result, due at 10:30. If it is an infection, a nurse starts antibiotics within the hour. If it is not, a nurse checks again at 14:00.',
  [
    task('Nurse', 'Take blood', 'done at 09:40'),
    arrow,
    task('Doctor', 'Judge the result', 'due at 10:30', true),
    arrow,
    stack([
      task('If it is an infection', 'Start antibiotics', 'nurse, within the hour'),
      task('If it is not', 'Check again', 'nurse, at 14:00'),
    ]),
  ],
);

const command = `curl -fsSLO \\
${REPO}/releases/latest/download/compose.yaml
docker compose up --wait`;

const data = {
  '@context': 'https://schema.org',
  '@type': 'SoftwareSourceCode',
  name: 'FerroTASK',
  description: 'A server that runs care plans and decision rules on an openEHR record.',
  url: 'https://ferrotask.eu/',
  codeRepository: REPO,
  programmingLanguage: 'Rust',
  license: file('LICENSE'),
  publisher: { '@id': 'https://ferrohealth.eu/#publisher' },
};

/** @type {import('@ferrohealth/site').PageModule['default']} */
export default async ({ figures, record }) => {
  // What a badge of this repository says; conformance.sh holds each badge to the record it is drawn from.
  const badge = async (name) => (await record(`../../conformance/badges/${name}.json`)).message;
  const ratio = async (name) => (await badge(name)).split('/');
  const cases = async (name) => (await ratio(name)).join(' / ');
  const [safe, uses] = await ratio('post-quantum');
  const rest = await badge('spec-its-rest');
  const hooks = await badge('spec-cds-hooks');
  const release = figures.release('FerroTASK');

  return {
    title: 'FerroTASK: what has to happen next, and who does it',
    description:
      'FerroTASK is a server that runs care plans. It reads the patient’s record, shows which tasks are due and writes the results back.',
    data,
    main: [
      opening({
        title: 'What has to happen next, and who does it',
        lead: 'FerroTASK is a server that runs care plans. It reads the patient’s record, shows which tasks are due and writes the results back.',
        actions: [
          ['Run it', '#run'],
          ['Read the documentation', DOCS],
        ],
        picture: plan,
      }),
      section({
        title: 'What it does',
        id: 'does',
        body: does([
          ['Runs what clinicians wrote', 'A plan is a file. It runs after a clinical approver has approved it.'],
          ['Gives advice', 'Rules read the record, and their advice can appear in the record system itself.'],
          ['Watches the clock', 'It keeps deadlines, repeats and pauses.'],
          ['Leaves people in charge', 'Writing to the record without a person is switched off until you allow it.'],
          ['Keeps a history', 'Every step is kept, in a form that shows a later change.'],
        ]),
      }),
      section({
        title: 'Measured',
        id: 'measured',
        body: [
          text('Test cases for the rules of the two drafts, and how fast FerroTASK runs plans.'),
          list([
            ['Cases for care plans', await cases('tp-cases'), file('conformance/tp-cases/pass-list.txt')],
            ['Cases for decision rules', await cases('cds-cases'), file('conformance/cds-cases/pass-list.txt')],
          ]),
          heading('Speed'),
          list([
            [
              'Starting a plan, 99 of 100 within',
              await badge('bench-activation'),
              file('conformance/bench/definition.json'),
            ],
            [
              'Writing one step to the history, 99 of 100 within',
              await badge('bench-history'),
              file('conformance/bench/history.json'),
            ],
            [
              'Noticing a change in the record, 99 of 100 within',
              await badge('bench-feed-lag'),
              file('conformance/bench/change.json'),
            ],
            [
              'A deadline that fires late, 99 of 100 within',
              await badge('bench-timer-lag'),
              file('conformance/bench/core.json'),
            ],
            ['Deadlines handled', await badge('bench-timer-claims'), file('conformance/bench/core.json')],
            [
              'Storage per running plan',
              await badge('bench-execution-bytes'),
              file('conformance/bench/definition.json'),
            ],
          ]),
          note(
            'Self-tested. “At 50k” says how many plans, steps or deadlines were stored during the test. Each figure links to its record.',
          ),
        ].join('\n'),
      }),
      section({
        title: 'What it covers',
        id: 'covers',
        body: facts([
          [
            'Care plans',
            'Loads, approves and runs them, with tasks, groups, repeats, deadlines, pauses and proposals.',
            [['The draft', `${DOCS}/drafts/proc`]],
          ],
          [
            'Decision rules',
            'Modules that read the record and return an output, a card or an action, with an explanation that shows no patient values.',
            [['The draft', `${DOCS}/drafts/cds`]],
          ],
          ['Advice in the record system', `HL7 CDS Hooks ${hooks}, at <code>/cds-services</code>.`],
          [
            'The record',
            'Read with stored AQL, followed through the record’s change feed, and every result written back as a contribution.',
            [['The grants it needs', file('docs/deployment.md')]],
          ],
          [
            'Work list',
            'Who may claim, start and finish which task. A person sees only tasks of records their own access reaches.',
          ],
          [
            'REST API',
            'Under <code>/ferrotask/rest/openehr/v1</code>, checked as a SMART App Launch 2.2.0 server.',
            [['OpenAPI', file('app/ferrotask-server/openapi.json')]],
          ],
          [
            'Operator API',
            'What runs, what needs attention and who did what, without a patient number or a clinical value in any answer.',
            [['OpenAPI', file('app/ferrotask-server/openapi-operator.json')]],
          ],
          [
            'History',
            'Every step in a signed chain, so a later change shows. Changes to settings and plans go into a journal outside the database.',
            [['Architecture', file('docs/architecture.md')]],
          ],
          [
            'Console',
            'Built: overview, running plans, queues and the lists of definitions, with no patient data on any page.',
          ],
          [
            'Planned',
            'Console pages to write, approve, compare and deploy plans and rules, a drawing of a running plan, settings, and the audit log.',
            [['Roadmap', `${REPO}/milestones`]],
          ],
          [
            'Encryption',
            `Safe against quantum computers in ${safe} of ${uses} uses that a standard covers.`,
            [['Every use', file('docs/post-quantum.md')]],
          ],
        ]),
      }),
      section({
        title: 'Standards it speaks',
        id: 'standards',
        body: text(
          `openEHR REST API ${rest} and HL7 CDS Hooks ${hooks}. Plans and rules follow our own drafts for openEHR, which openEHR has not adopted.`,
        ),
      }),
      section({
        title: 'Run it',
        id: 'run',
        body: [
          text('With Docker, on your own machine:'),
          code(command),
          note(
            `Between the two, make the secret files that the first lines of <code>compose.yaml</code> list. The <a href="${REPO}#quick-start">quick start</a> goes on from there.`,
          ),
          heading('Other ways'),
          facts([
            [
              'Docker Compose',
              'The command above, with PostgreSQL. The <code>family</code> profile adds the console, FerroSMART, a sign-in server and FerroEHR.',
              [
                ['Quick start', `${REPO}#quick-start`],
                ['over HTTPS', file('docs/https.md')],
              ],
            ],
            [
              'Images',
              '<code>ghcr.io/ferrohealth/ferrotask</code> and <code>ferrotask-console</code>, for amd64 and arm64.',
              [['Releases', file('docs/release.md')]],
            ],
            [
              'Programs',
              '<code>ferrotask</code> and <code>ferrotask-console</code> for both, with signed proof of where they were built (SLSA Build Level 3) and a list of their components (SBOM).',
              [['Latest release', `${REPO}/releases/latest`]],
            ],
            [
              'It needs',
              'PostgreSQL 18 or 19, an openEHR server, a SMART authorization server, a FHIR terminology server for some rules, and a place outside the database for its journal.',
              [
                ['Deployment', file('docs/deployment.md')],
                ['backup and restore', file('docs/backup-and-restore.md')],
              ],
            ],
          ]),
        ].join('\n'),
      }),
      section({
        title: 'In the family',
        id: 'family',
        body:
          text(
            'FerroTASK reads and writes in <a href="https://ferroehr.eu/">FerroEHR</a> or another openEHR server, asks <a href="https://ferroterm.eu/">FerroTERM</a> what a code means and checks the access <a href="https://ferrosmart.eu/">FerroSMART</a> gives.',
          ) + text('<a href="https://ferrohealth.eu/">All seven products on ferrohealth.eu</a>'),
      }),
      section({
        title: 'Documentation',
        id: 'documentation',
        body: doors([
          {
            title: 'Evaluate',
            about: 'Does it fit?',
            links: [
              ['What it implements', `${REPO}#what-it-implements`],
              ['Architecture', file('docs/architecture.md')],
              ['Licence', file('LICENSE')],
            ],
          },
          {
            title: 'The texts',
            about: 'What it is built on',
            links: [
              ['Task Planning draft', `${DOCS}/drafts/proc`],
              ['Decision support draft', `${DOCS}/drafts/cds`],
              ['Governance profile', file('docs/governance/ferrohealth_governance_profile.adoc')],
              ['Gaps we found', `${REPO}/issues?q=label%3Aerrata`],
            ],
          },
          {
            title: 'Operate',
            about: 'What does running it take?',
            links: [
              ['Deployment', file('docs/deployment.md')],
              ['Backup and restore', file('docs/backup-and-restore.md')],
              ['Releases', file('docs/release.md')],
            ],
          },
          {
            title: 'Contribute',
            about: 'How is the work organised?',
            links: [
              ['Contributing', file('CONTRIBUTING.md')],
              ['Support', file('SUPPORT.md')],
              ['Changelog', file('CHANGELOG.md')],
            ],
          },
          {
            title: 'Project',
            links: [
              ['Releases', `${REPO}/releases`],
              ['Roadmap', `${REPO}/milestones`],
              ['Issues', `${REPO}/issues`],
              ['Security policy', `${REPO}/security/policy`],
            ],
          },
        ]),
      }),
      section({
        title: 'Where it stands',
        id: 'status',
        deep: true,
        body: `${say(`Release ${release.version}, <span class="whole">${day(release.published)}</span>.`)}
<div class="stands"><p>FerroTASK is not certified and has no CE marking. The test results we publish are our own.</p>
<p>Free to test, and free for non-commercial use. A hospital that runs it for its patients, or a company in its business, needs a <a href="https://ferrohealth.eu/licence/">commercial licence</a>.</p></div>`,
      }),
    ].join('\n'),
  };
};
