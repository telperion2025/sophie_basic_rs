10 DIM P(1)
20 P(0)=NEW(Item,"A")
30 P(1)=NEW(Item,"B")
40 PRINT P(0).name$;P(1).name$
50 P(0).name$="C"
60 PRINT P(0).name$
70 END
100 CLASS Item
110 PUBLIC name$
120 SUB NEW(n$):name$=n$:ENDPROC
130 ENDCLASS
