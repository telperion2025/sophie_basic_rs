10 S=NEW(Savings,100)
20 S.deposit(50)
30 S.addinterest()
40 PRINT S.balance
50 END
100 CLASS Account
110 PRIVATE bal
120 SUB NEW(start):bal=start:ENDPROC
130 SUB deposit(n):bal=bal+n:ENDPROC
140 PROPERTY balance
150 GET
160 =bal
170 ENDGET
180 ENDPROPERTY
190 ENDCLASS
200 CLASS Savings INHERITS Account
210 SUB addinterest()
220   deposit(5)
230 ENDSUB
240 ENDCLASS
