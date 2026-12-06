10 REM Host file channels
20 F=OPENOUT("sophie_file_demo.txt")
30 PRINT#F,"SOPHIE,";42
40 CLOSE#F
50 G=OPENIN("sophie_file_demo.txt")
60 INPUT#G,S$,N
70 CLOSE#G
80 PRINT S$;N
