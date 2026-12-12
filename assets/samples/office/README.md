# Office sample files

Fictional sample documents for screenshots and manual testing of the office viewer.
The binary files are made from the text sources next to them with LibreOffice:

```
soffice --headless --convert-to xlsx budget.fods
soffice --headless --convert-to ods budget.fods
soffice --headless --convert-to 'docx:MS Word 2007 XML' workshop-plan.html
soffice --headless --convert-to odt workshop-plan.docx
soffice --headless --convert-to pptx kickoff.fodp
soffice --headless --convert-to odp kickoff.fodp
```
