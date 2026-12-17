- A stored `change_feed_reader` name that names no reader stops the change
  lane's round with a logged error; the lane no longer polls by AQL in its
  place. The settings validation refuses such a name at `change_feed_reader`.
