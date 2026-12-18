- The console compares two loaded versions of a work plan, task definition or
  decision module at `/definitions/{id}/compare`: a count of the added,
  removed and changed places, then each change by its place, as a readable
  place and a JSON pointer, with the earlier and the later value. With no
  version chosen it compares with the last published version before this
  one, and it refuses two identifiers that are not versions of one
  artefact. The approval card links to it as "Review the changes".
