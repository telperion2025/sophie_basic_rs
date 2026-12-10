100 REM SOPHIE BASIC remote storage library
110 REM USE "lib/storage.bas" AS store
120 REM
130 REM Paths are relative to the agent's configured storage root.
200 DEF FN STORAGE_INFO$(H%)
210 =HW(H%,"storage.info")
220 ENDPROC

300 DEF FN STORAGE_LIST$(H%,P$)
310 =HW(H%,"storage.list",P$)
320 ENDPROC

400 DEF FN STORAGE_READ$(H%,P$,N%)
410 =HW(H%,"storage.read",P$,N%)
420 ENDPROC

500 DEF FN STORAGE_HEX$(H%,P$,N%)
510 =HW(H%,"storage.readhex",P$,N%)
520 ENDPROC

600 DEF PROC STORAGE_WRITE(H%,P$,D$)
610 HW H%,"storage.write",P$,D$
620 ENDPROC

700 DEF PROC STORAGE_MKDIR(H%,P$)
710 HW H%,"storage.mkdir",P$
720 ENDPROC

800 DEF PROC STORAGE_REMOVE(H%,P$)
810 HW H%,"storage.remove",P$
820 ENDPROC

900 DEF FN STORAGE_STAT$(H%,P$)
910 =HW(H%,"storage.stat",P$)
920 ENDPROC
