10 H=HWOPEN("fake")
20 HW H,"gpio.mode",17,"out"
30 HW H,"gpio.write",17,1
40 PRINT HW(H,"gpio.read",17)
50 HWCLOSE H
60 PRINT "CLOSED"
