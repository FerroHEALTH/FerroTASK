// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/** @type {import('@ferrohealth/site').Site} */
export default {
  brand: 'ferrotask',
  name: 'FerroTASK',
  url: 'https://ferrotask.eu',
  mark: '/assets/brand/ferrotask-icon-dark.svg',
  favicon: '/assets/brand/favicon.svg',
  nav: [
    ['Documentation', 'https://github.com/FerroHEALTH/FerroTASK/tree/main/docs'],
    ['GitHub', 'https://github.com/FerroHEALTH/FerroTASK'],
    ['Part of FerroHEALTH', 'https://ferrohealth.eu/'],
  ],
  footer: {
    links: [
      ['info@cadasto.com', 'mailto:info@cadasto.com'],
      ['Security', 'https://ferrohealth.eu/security/'],
      ['Licence', 'https://ferrohealth.eu/licence/'],
    ],
    small:
      'HL7® and FHIR® are registered trademarks of Health Level Seven International, and openEHR® of the openEHR Foundation. Neither endorses FerroTASK.',
  },
};
