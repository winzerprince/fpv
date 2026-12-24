# 0005 — Audio and video each open the file themselves

**Decision.** The audio thread and the video thread each have their own
FFmpeg reader on the same file. There is no shared demuxer.

**Why.** The usual design reads the file once and hands packets to two
decoders through queues. Then the reader must stop when a queue is full, and
if the video queue is the full one (slow decode), sound packets stop flowing
too: the audio cut-out this project exists to avoid. Avoiding that takes
careful queue sizing and policy. With two independent readers the problem
cannot occur, and seeking each stream is trivial.

**What we gave up.** The file's bytes are read twice (the operating system's
cache serves most of the second read), and each reader skips the other's
packets. To measure on an idle machine; if it shows up, mark unwanted
streams as discardable in each reader.

**Revisit if** network sources are added (two connections) or the double
read shows in measurements.
