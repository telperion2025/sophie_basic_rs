10 a=NEW(Account,100)
20 a.deposit(50)
30 PRINT a.balance
40 a.balance=10
50 PRINT a.balance
60 END
100 CLASS Account
110 PRIVATE bal
120 SUB NEW(start)
130 bal=start
140 ENDSUB
150 SUB deposit(n)
160 bal=bal+n
170 ENDSUB
180 PROPERTY balance
190 GET
200 =bal
210 ENDGET
220 SET(v)
230 bal=v
240 ENDSET
250 ENDPROPERTY
260 ENDCLASS
