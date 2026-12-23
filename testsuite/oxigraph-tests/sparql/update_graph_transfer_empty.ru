PREFIX : <http://example.com/>

CREATE GRAPH :empty;
INSERT DATA {
    :s :p :keep .
    GRAPH :target { :s :p :replace }
};
COPY :empty TO :target;
CLEAR GRAPH :target;
ADD :empty TO :added;
CLEAR GRAPH :added;
MOVE :empty TO :moved;
CLEAR GRAPH :moved;
CREATE GRAPH :empty;
COPY SILENT :missing TO DEFAULT;
MOVE SILENT :missing TO DEFAULT
